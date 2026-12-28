use super::{Context, GlError, Handle};
use anyhow::{Result, ensure};
use std::collections::HashMap;

// GLsync is pointer-valued. Only context-local monotonic names go over IPC.
pub(super) struct Syncs {
    fence: unsafe extern "C" fn(u32, u32) -> Handle,
    delete: unsafe extern "C" fn(Handle),
    client_wait: unsafe extern "C" fn(Handle, u32, u64) -> u32,
    wait: unsafe extern "C" fn(Handle, u32, u64),
    get: unsafe extern "C" fn(Handle, u32, i32, *mut i32, *mut i32),
    last: u32,
    objects: HashMap<u32, Handle>,
}

impl Syncs {
    pub(super) fn new(
        fence: unsafe extern "C" fn(u32, u32) -> Handle,
        delete: unsafe extern "C" fn(Handle),
        client_wait: unsafe extern "C" fn(Handle, u32, u64) -> u32,
        wait: unsafe extern "C" fn(Handle, u32, u64),
        get: unsafe extern "C" fn(Handle, u32, i32, *mut i32, *mut i32),
    ) -> Self {
        Self {
            fence,
            delete,
            client_wait,
            wait,
            get,
            last: 0,
            objects: HashMap::new(),
        }
    }

    fn lookup(&self, id: u32) -> Result<Handle> {
        Ok(*self.objects.get(&id).ok_or(GlError(0x0502))?)
    }
}

impl Context {
    pub(crate) fn fence_sync(&mut self, id: u32) -> Result<()> {
        let syncs = self.syncs.as_mut().ok_or(GlError(0x0502))?;
        ensure!(id > syncs.last, "reused sync handle");
        if syncs.objects.len() >= obscura_webgl::protocol::MAX_SYNCS {
            return Err(GlError(0x0505).into());
        }
        syncs.objects.try_reserve(1).map_err(|_| GlError(0x0505))?;
        let handle = unsafe { (syncs.fence)(0x9117, 0) };
        self.check_error()?;
        if handle.is_null() {
            return Err(GlError(0x0505).into());
        }
        let syncs = self.syncs.as_mut().unwrap();
        syncs.objects.insert(id, handle);
        syncs.last = id;
        Ok(())
    }

    pub(crate) fn delete_sync(&mut self, id: u32) -> Result<()> {
        let syncs = self.syncs.as_ref().ok_or(GlError(0x0502))?;
        unsafe { (syncs.delete)(syncs.lookup(id)?) };
        self.check_error()?;
        self.syncs.as_mut().unwrap().objects.remove(&id);
        Ok(())
    }

    pub(crate) fn client_wait_sync(&mut self, id: u32, flags: u32) -> Result<u32> {
        let syncs = self.syncs.as_ref().ok_or(GlError(0x0502))?;
        // The protocol has no timeout field. Client waits can only poll.
        let status = unsafe { (syncs.client_wait)(syncs.lookup(id)?, flags, 0) };
        self.check_error()?;
        Ok(status)
    }

    pub(crate) fn wait_sync(&mut self, id: u32) -> Result<()> {
        let syncs = self.syncs.as_ref().ok_or(GlError(0x0502))?;
        // Server-side dependency, queued without waiting on the calling thread.
        unsafe { (syncs.wait)(syncs.lookup(id)?, 0, u64::MAX) };
        self.check_error()
    }

    pub(crate) fn sync_parameter(&mut self, id: u32, pname: u32) -> Result<i32> {
        let syncs = self.syncs.as_ref().ok_or(GlError(0x0502))?;
        let mut value = 0;
        unsafe {
            (syncs.get)(
                syncs.lookup(id)?,
                pname,
                1,
                std::ptr::null_mut(),
                &mut value,
            )
        };
        self.check_error()?;
        Ok(value)
    }
}
