use super::{Context, GlError};
use anyhow::{ensure, Result};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};

pub(super) struct Feedback {
    pub(super) create: unsafe extern "C" fn(i32, *mut u32),
    pub(super) delete: unsafe extern "C" fn(i32, *const u32),
    pub(super) bind: unsafe extern "C" fn(u32, u32),
    pub(super) bind_base: unsafe extern "C" fn(u32, u32, u32),
    pub(super) varyings: unsafe extern "C" fn(u32, i32, *const *const c_char, u32),
    pub(super) varying:
        unsafe extern "C" fn(u32, u32, i32, *mut i32, *mut i32, *mut u32, *mut c_char),
    pub(super) begin: unsafe extern "C" fn(u32),
    pub(super) end: unsafe extern "C" fn(),
    pub(super) pause: unsafe extern "C" fn(),
    pub(super) resume: unsafe extern "C" fn(),
    pub(super) pointer: unsafe extern "C" fn(u32, i32, u32, i32, *const c_void),
    pub(super) draw_buffers: unsafe extern "C" fn(i32, *const u32),
    pub(super) names: HashMap<u32, u32>,
    pub(super) last: u32,
}

impl Context {
    fn feedback_api(&self) -> Result<&Feedback> {
        self.feedback.as_ref().ok_or_else(|| GlError(0x0502).into())
    }

    pub(crate) fn create_feedback(&mut self, id: u32) -> Result<()> {
        let api = self.feedback_api()?;
        ensure!(id > api.last, "feedback handle reused");
        if api.names.len() >= 128 {
            return Err(GlError(0x0505).into());
        }
        let mut native = 0;
        unsafe {
            (api.create)(1, &mut native);
        }
        self.check_error()?;
        if native == 0 {
            return Err(GlError(0x0505).into());
        }
        let api = self.feedback.as_mut().unwrap();
        api.last = id;
        api.names.insert(id, native);
        Ok(())
    }

    pub(crate) fn bind_feedback(&mut self, id: u32) -> Result<()> {
        let api = self.feedback_api()?;
        let native = if id == 0 {
            0
        } else {
            *api.names.get(&id).ok_or(GlError(0x0502))?
        };
        unsafe {
            (api.bind)(0x8e22, native);
        }
        self.check_error()?;
        self.vertex_arrays.as_mut().unwrap().feedback_current = id;
        Ok(())
    }

    pub(crate) fn delete_feedback(&mut self, id: u32) -> Result<()> {
        let api = self.feedback_api()?;
        let native = api.names.get(&id).ok_or(GlError(0x0502))?;
        unsafe {
            (api.delete)(1, native);
        }
        self.check_error()?;
        self.feedback.as_mut().unwrap().names.remove(&id);
        self.vertex_arrays
            .as_mut()
            .unwrap()
            .release_feedback(id, &mut self.buffer_bytes);
        Ok(())
    }

    pub(crate) fn feedback_buffer(&mut self, index: u32, id: u32) -> Result<()> {
        let api = self.feedback_api()?;
        let native = if id == 0 {
            0
        } else {
            let b = self.buffers.get(&id).ok_or(GlError(0x0502))?;
            if b.target == 0x8893 {
                return Err(GlError(0x0502).into());
            }
            b.native
        };
        unsafe {
            (api.bind_base)(0x8c8e, index, native);
        }
        self.check_error()?;
        if let Some(buffer) = self.buffers.get_mut(&id) {
            buffer.target = 0x8892;
        }
        self.vertex_arrays
            .as_mut()
            .unwrap()
            .attach_feedback(index, id, &mut self.buffer_bytes);
        Ok(())
    }

    pub(crate) fn set_feedback_varyings(
        &self,
        program: u32,
        mode: u32,
        names: Vec<String>,
    ) -> Result<()> {
        let api = self.feedback_api()?;
        let p = self.programs.get(&program).ok_or(GlError(0x0502))?;
        ensure!(names.len() <= 128, "too many feedback varyings");
        let strings: Vec<_> = names
            .into_iter()
            .map(CString::new)
            .collect::<std::result::Result<_, _>>()?;
        let pointers: Vec<_> = strings.iter().map(|s| s.as_ptr()).collect();
        unsafe {
            (api.varyings)(p.native, pointers.len() as i32, pointers.as_ptr(), mode);
        }
        self.check_error()
    }

    pub(crate) fn feedback_varying(&self, program: u32, index: u32) -> Result<Vec<u8>> {
        let api = self.feedback_api()?;
        let p = self.programs.get(&program).ok_or(GlError(0x0502))?;
        let (mut length, mut size, mut kind) = (0, 0, 0);
        let mut name = [0u8; 257];
        unsafe {
            (api.varying)(
                p.native,
                index,
                257,
                &mut length,
                &mut size,
                &mut kind,
                name.as_mut_ptr().cast(),
            );
        }
        self.check_error()?;
        ensure!(
            (0..=256).contains(&length),
            "invalid feedback varying length"
        );
        let mut reply = Vec::with_capacity(268);
        reply.extend(size.to_le_bytes());
        reply.extend(kind.to_le_bytes());
        reply.extend(length.to_le_bytes());
        reply.extend(&name[..256]);
        Ok(reply)
    }

    pub(crate) fn begin_feedback(&mut self, mode: u32) -> Result<()> {
        let api = self.feedback_api()?;
        unsafe {
            (api.begin)(mode);
        }
        self.check_error()?;
        let arrays = self.vertex_arrays.as_mut().unwrap();
        arrays.active_feedback.insert(arrays.feedback_current);
        Ok(())
    }

    pub(crate) fn end_feedback(&mut self) -> Result<()> {
        let api = self.feedback_api()?;
        unsafe {
            (api.end)();
        }
        self.check_error()?;
        let arrays = self.vertex_arrays.as_mut().unwrap();
        arrays.active_feedback.remove(&arrays.feedback_current);
        Ok(())
    }

    pub(crate) fn pause_feedback(&self, pause: bool) -> Result<()> {
        let api = self.feedback_api()?;
        unsafe {
            if pause {
                (api.pause)();
            } else {
                (api.resume)();
            }
        }
        self.check_error()
    }

    pub(crate) fn integer_pointer(
        &mut self,
        index: u32,
        buffer: u32,
        size: u32,
        kind: u32,
        stride: u32,
        offset: u32,
    ) -> Result<()> {
        let pointer = self.feedback_api()?.pointer;
        let width = match kind {
            0x1400 | 0x1401 => 1,
            0x1402 | 0x1403 => 2,
            0x1404 | 0x1405 => 4,
            _ => return Err(GlError(0x0500).into()),
        };
        if !(1..=4).contains(&size) || stride > 255 {
            return Err(GlError(0x0501).into());
        }
        if offset > i32::MAX as u32
            || !stride.is_multiple_of(width)
            || !offset.is_multiple_of(width)
            || (buffer == 0 && offset != 0)
        {
            return Err(GlError(0x0502).into());
        }
        if buffer == 0 {
            unsafe {
                (self.vertex_api.bind)(0x8892, 0);
            }
            self.check_error()?;
        } else {
            self.bind_buffer(buffer, 0x8892)?;
        }
        unsafe {
            pointer(
                index,
                size as i32,
                kind,
                stride as i32,
                offset as usize as *const c_void,
            );
        }
        self.check_error()?;
        self.vertex_arrays
            .as_mut()
            .unwrap()
            .attach(index, buffer, &mut self.buffer_bytes);
        Ok(())
    }

    pub(crate) fn draw_buffers(&self, buffers: &[u32]) -> Result<()> {
        let api = self.feedback_api()?;
        ensure!(buffers.len() <= 16, "too many draw buffers");
        unsafe {
            (api.draw_buffers)(buffers.len() as i32, buffers.as_ptr());
        }
        self.check_error()
    }
}
