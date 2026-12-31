use super::{Context, GlError};
use anyhow::{Result, ensure};
use std::collections::HashMap;

pub(super) struct OcclusionQueries {
    gen: unsafe extern "C" fn(i32, *mut u32),
    delete: unsafe extern "C" fn(i32, *const u32),
    begin: unsafe extern "C" fn(u32, u32),
    end: unsafe extern "C" fn(u32),
    get_uiv: unsafe extern "C" fn(u32, u32, *mut u32),
    last: u32,
    objects: HashMap<u32, u32>,
    active: HashMap<u32, u32>,
}

impl OcclusionQueries {
    pub(super) fn new(
        gen: unsafe extern "C" fn(i32, *mut u32),
        delete: unsafe extern "C" fn(i32, *const u32),
        begin: unsafe extern "C" fn(u32, u32),
        end: unsafe extern "C" fn(u32),
        get_uiv: unsafe extern "C" fn(u32, u32, *mut u32),
    ) -> Self {
        Self {
            gen,
            delete,
            begin,
            end,
            get_uiv,
            last: 0,
            objects: HashMap::new(),
            active: HashMap::new(),
        }
    }

    fn lookup(&self, id: u32) -> Result<u32> {
        Ok(*self.objects.get(&id).ok_or(GlError(0x0502))?)
    }
}

impl Context {
    pub(crate) fn create_query(&mut self, id: u32) -> Result<()> {
        let queries = self.occlusion.as_mut().ok_or(GlError(0x0502))?;
        ensure!(id > queries.last, "reused query handle");
        if queries.objects.len() >= obscura_webgl::protocol::MAX_QUERIES {
            return Err(GlError(0x0505).into());
        }
        queries.objects.try_reserve(1).map_err(|_| GlError(0x0505))?;
        let mut native = 0u32;
        unsafe { (queries.gen)(1, &mut native) };
        self.check_error()?;
        if native == 0 {
            return Err(GlError(0x0505).into());
        }
        let queries = self.occlusion.as_mut().unwrap();
        queries.objects.insert(id, native);
        queries.last = id;
        Ok(())
    }

    pub(crate) fn delete_query(&mut self, id: u32) -> Result<()> {
        let queries = self.occlusion.as_ref().ok_or(GlError(0x0502))?;
        let native = queries.lookup(id)?;
        unsafe { (queries.delete)(1, &native) };
        self.check_error()?;
        let queries = self.occlusion.as_mut().unwrap();
        queries.objects.remove(&id);
        queries.active.retain(|_, active_id| *active_id != id);
        Ok(())
    }

    pub(crate) fn begin_query(&mut self, target: u32, id: u32) -> Result<()> {
        let queries = self.occlusion.as_ref().ok_or(GlError(0x0502))?;
        if queries.active.contains_key(&target) {
            return Err(GlError(0x0502).into());
        }
        let native = queries.lookup(id)?;
        unsafe { (queries.begin)(target, native) };
        self.check_error()?;
        self.occlusion.as_mut().unwrap().active.insert(target, id);
        Ok(())
    }

    pub(crate) fn end_query(&mut self, target: u32) -> Result<()> {
        let queries = self.occlusion.as_ref().ok_or(GlError(0x0502))?;
        if !queries.active.contains_key(&target) {
            return Err(GlError(0x0502).into());
        }
        unsafe { (queries.end)(target) };
        self.check_error()?;
        self.occlusion.as_mut().unwrap().active.remove(&target);
        Ok(())
    }

    pub(crate) fn get_query_parameter(&mut self, id: u32, pname: u32) -> Result<u32> {
        let queries = self.occlusion.as_ref().ok_or(GlError(0x0502))?;
        if queries.active.values().any(|&active_id| active_id == id) {
            return Err(GlError(0x0502).into());
        }
        let native = queries.lookup(id)?;
        let mut value = 0u32;
        unsafe { (queries.get_uiv)(native, pname, &mut value) };
        self.check_error()?;
        Ok(value)
    }
}
