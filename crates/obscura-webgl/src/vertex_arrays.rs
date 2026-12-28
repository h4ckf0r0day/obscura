use super::{Context, GlError};
use anyhow::{ensure, Result};
use std::collections::HashMap;

#[derive(Default)]
struct Array {
    native: u32,
    // The element buffer uses u32::MAX, outside the vertex attribute range.
    bindings: HashMap<u32, u32>,
}

pub(super) struct VertexArrays {
    create: unsafe extern "C" fn(i32, *mut u32),
    bind: unsafe extern "C" fn(u32),
    delete: unsafe extern "C" fn(i32, *const u32),
    last: u32,
    current: u32,
    objects: HashMap<u32, Array>,
    retained: HashMap<u32, usize>,
    pub(super) feedback_current: u32,
    pub(super) active_feedback: std::collections::HashSet<u32>,
    feedback_buffers: HashMap<(u32, u32), u32>,
}

impl VertexArrays {
    pub(super) fn new(
        create: unsafe extern "C" fn(i32, *mut u32),
        bind: unsafe extern "C" fn(u32),
        delete: unsafe extern "C" fn(i32, *const u32),
    ) -> Self {
        Self {
            create,
            bind,
            delete,
            last: 0,
            current: 0,
            objects: HashMap::from([(0, Array::default())]),
            retained: HashMap::new(),
            feedback_current: 0,
            active_feedback: Default::default(),
            feedback_buffers: HashMap::new(),
        }
    }

    pub(super) fn attach(&mut self, slot: u32, buffer: u32, bytes: &mut usize) {
        let bindings = &mut self.objects.get_mut(&self.current).unwrap().bindings;
        let old = if buffer == 0 {
            bindings.remove(&slot)
        } else {
            bindings.insert(slot, buffer)
        };
        if old.is_some_and(|id| self.retained.contains_key(&id)) {
            self.collect(bytes);
        }
    }

    pub(super) fn retained_element(&self, id: u32) -> Option<usize> {
        if self.objects.get(&self.current)?.bindings.get(&u32::MAX) != Some(&id) {
            return None;
        }
        self.retained.get(&id).copied()
    }

    pub(super) fn retained_count(&self) -> usize {
        self.retained.len()
    }

    pub(super) fn resize_retained_element(&mut self, id: u32, size: usize) -> Result<()> {
        ensure!(
            self.retained_element(id).is_some(),
            "missing retained element buffer"
        );
        self.retained.insert(id, size);
        Ok(())
    }

    // GLES detaches deleted buffers only from the currently bound array.
    // Keep charging hidden allocations until the last VAO releases them.
    pub(super) fn detach_deleted(&mut self, id: u32, size: usize, bytes: &mut usize) {
        self.objects
            .get_mut(&self.current)
            .unwrap()
            .bindings
            .retain(|_, b| *b != id);
        self.feedback_buffers
            .retain(|&(owner, _), b| owner != self.feedback_current || *b != id);
        self.retained.insert(id, size);
        self.collect(bytes);
    }

    pub(super) fn read_conflicts_with_feedback(&self, target: u32, id: u32) -> bool {
        (target == 0x8c8e && !self.active_feedback.is_empty())
            || self.buffer_conflicts_with_feedback(target, id)
    }

    // A paused feedback object retains its output storage even after the
    // current binding changes. Do not reject writes to unrelated buffers.
    pub(super) fn buffer_conflicts_with_feedback(&self, target: u32, id: u32) -> bool {
        self.feedback_buffers.iter().any(|(&(owner, _), &buffer)| {
            buffer == id
                && ((owner == self.feedback_current && target != 0x8c8e)
                    || self.active_feedback.contains(&owner))
        })
    }

    pub(super) fn attach_feedback(&mut self, index: u32, id: u32, bytes: &mut usize) {
        let key = (self.feedback_current, index);
        if id == 0 {
            self.feedback_buffers.remove(&key);
        } else {
            self.feedback_buffers.insert(key, id);
        }
        self.collect(bytes);
    }

    pub(super) fn release_feedback(&mut self, id: u32, bytes: &mut usize) {
        self.feedback_buffers.retain(|&(owner, _), _| owner != id);
        if self.feedback_current == id {
            self.feedback_current = 0;
        }
        self.collect(bytes);
    }

    fn collect(&mut self, bytes: &mut usize) {
        self.retained.retain(|id, size| {
            let live = self.feedback_buffers.values().any(|b| b == id)
                || self
                    .objects
                    .values()
                    .any(|a| a.bindings.values().any(|b| b == id));
            if !live {
                *bytes -= *size;
            }
            live
        });
    }
}

impl Context {
    pub(crate) fn bind_element_buffer(&mut self, id: u32) -> Result<()> {
        if self.vertex_arrays.is_none() {
            return Err(GlError(0x0502).into());
        }
        if id != 0 {
            // Restoring an existing binding via a VAO is permitted. An
            // explicit bind must always refer to a live name.
            if !self.buffers.contains_key(&id) {
                return Err(GlError(0x0502).into());
            }
            return self.bind_buffer(id, 0x8893);
        }
        unsafe { (self.vertex_api.bind)(0x8893, 0) };
        self.check_error()?;
        self.vertex_arrays
            .as_mut()
            .unwrap()
            .attach(u32::MAX, 0, &mut self.buffer_bytes);
        Ok(())
    }

    pub(crate) fn create_vertex_array(&mut self, id: u32) -> Result<()> {
        let arrays = self.vertex_arrays.as_ref().ok_or(GlError(0x0502))?;
        ensure!(id > arrays.last, "reused vertex array handle");
        if arrays.objects.len() > 128 {
            return Err(GlError(0x0505).into());
        }
        let mut array = Array::default();
        unsafe {
            (arrays.create)(1, &mut array.native);
        }
        self.check_error()?;
        if array.native == 0 {
            return Err(GlError(0x0505).into());
        }
        let arrays = self.vertex_arrays.as_mut().unwrap();
        arrays.objects.insert(id, array);
        arrays.last = id;
        Ok(())
    }

    pub(crate) fn bind_vertex_array(&mut self, id: u32) -> Result<()> {
        let arrays = self.vertex_arrays.as_ref().ok_or(GlError(0x0502))?;
        let array = arrays.objects.get(&id).ok_or(GlError(0x0502))?;
        unsafe {
            (arrays.bind)(array.native);
        }
        self.check_error()?;
        self.vertex_arrays.as_mut().unwrap().current = id;
        Ok(())
    }

    pub(crate) fn delete_vertex_array(&mut self, id: u32) -> Result<()> {
        ensure!(id != 0, "cannot delete default vertex array");
        let arrays = self.vertex_arrays.as_ref().ok_or(GlError(0x0502))?;
        let array = arrays.objects.get(&id).ok_or(GlError(0x0502))?;
        unsafe {
            (arrays.delete)(1, &array.native);
        }
        self.check_error()?;
        let arrays = self.vertex_arrays.as_mut().unwrap();
        arrays.objects.remove(&id);
        if arrays.current == id {
            arrays.current = 0;
        }
        arrays.collect(&mut self.buffer_bytes);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn deleted_storage_remains_charged_until_inactive_array_releases_it() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut gl = super::Context::new_with_profile(
            std::path::Path::new(&runtime),
            2,
            2,
            true,
            false,
            false,
            true,
            false,
        )
        .unwrap();
        gl.create_vertex_array(1).unwrap();
        gl.bind_vertex_array(1).unwrap();
        gl.create_buffer(1).unwrap();
        gl.buffer_data(1, &[0; 32]).unwrap();
        gl.vertex_attrib_pointer(0, 1, 2, 0, 0).unwrap();
        gl.bind_vertex_array(0).unwrap();
        gl.delete_buffer(1).unwrap();
        assert_eq!(gl.buffer_bytes, 32);
        for id in 2..=128 {
            gl.create_buffer(id).unwrap();
        }
        assert!(gl.create_buffer(129).is_err());
        gl.delete_vertex_array(1).unwrap();
        assert_eq!(gl.buffer_bytes, 0);
        gl.create_buffer(129).unwrap();
        assert!(gl.bind_vertex_array(1).is_err());
        assert!(gl.create_vertex_array(1).is_err());
    }

    #[test]
    #[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR and native Linux graphics support"]
    fn retained_element_storage_follows_current_array_until_last_release() {
        let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
        let mut gl = super::Context::new_with_profile(
            std::path::Path::new(&runtime),
            1,
            1,
            true,
            false,
            false,
            true,
            false,
        )
        .unwrap();
        gl.create_buffer(1).unwrap();
        for array in [1, 2] {
            gl.create_vertex_array(array).unwrap();
            gl.bind_vertex_array(array).unwrap();
            gl.bind_element_buffer(1).unwrap();
        }
        gl.index_buffer_data(1, &[1, 2, 3]).unwrap();
        gl.bind_vertex_array(0).unwrap();
        gl.delete_buffer(1).unwrap();
        assert_eq!(gl.buffer_bytes, 3);
        assert!(gl.get_buffer_sub_data(1, 0x8893, 0, 3).is_err());
        assert!(gl.bind_element_buffer(1).is_err());
        gl.bind_vertex_array(1).unwrap();
        assert!(gl.bind_element_buffer(1).is_err());
        assert!(gl.buffer_data(1, &[0; 4]).is_err());
        assert_eq!(gl.get_buffer_sub_data(1, 0x8893, 0, 3).unwrap(), [1, 2, 3]);
        gl.index_buffer_data(1, &[8, 7, 6, 5]).unwrap();
        gl.buffer_sub_data(1, 0x8893, 2, &[9]).unwrap();
        assert_eq!(gl.buffer_bytes, 4);
        gl.bind_element_buffer(0).unwrap();
        assert!(gl.get_buffer_sub_data(1, 0x8893, 0, 4).is_err());
        assert_eq!(gl.buffer_bytes, 4);
        gl.bind_vertex_array(2).unwrap();
        assert_eq!(
            gl.get_buffer_sub_data(1, 0x8893, 0, 4).unwrap(),
            [8, 7, 9, 5]
        );
        gl.create_buffer(2).unwrap();
        gl.index_buffer_data(2, &[0, 1]).unwrap();
        assert_eq!(gl.buffer_bytes, 2);
        gl.delete_buffer(2).unwrap();
        assert_eq!(gl.buffer_bytes, 0);
    }
}
