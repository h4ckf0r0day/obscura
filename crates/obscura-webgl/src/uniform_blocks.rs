use super::{Context, GlError};
use anyhow::Result;
use std::ffi::{CString, c_char};

pub(super) struct UniformBlocks {
    pub(super) bind_range: unsafe extern "C" fn(u32, u32, u32, isize, isize),
    pub(super) indices: unsafe extern "C" fn(u32, i32, *const *const c_char, *mut u32),
    pub(super) properties: unsafe extern "C" fn(u32, i32, *const u32, u32, *mut i32),
    pub(super) block_index: unsafe extern "C" fn(u32, *const c_char) -> u32,
    pub(super) block_name: unsafe extern "C" fn(u32, u32, i32, *mut i32, *mut c_char),
    pub(super) block_property: unsafe extern "C" fn(u32, u32, u32, *mut i32),
    pub(super) binding: unsafe extern "C" fn(u32, u32, u32),
}

impl Context {
    fn block_program(&self, id: u32) -> Result<(&UniformBlocks, u32)> {
        let api = self.uniform_blocks.as_ref().ok_or(GlError(0x0502))?;
        let program = self.programs.get(&id).ok_or(GlError(0x0502))?;
        Ok((api, program.native))
    }

    pub(crate) fn uniform_index(&self, id: u32, name: &str, block: bool) -> Result<u32> {
        let (api, program) = self.block_program(id)?;
        let name = CString::new(name)?;
        let mut index = u32::MAX;
        unsafe {
            if block {
                index = (api.block_index)(program, name.as_ptr());
            } else {
                (api.indices)(program, 1, &name.as_ptr(), &mut index);
            }
        }
        self.check_error()?;
        Ok(index)
    }

    pub(crate) fn uniform_property(
        &self,
        id: u32,
        index: u32,
        pname: u32,
        block: bool,
    ) -> Result<Vec<u8>> {
        let (api, program) = self.block_program(id)?;
        let mut value = 0i32;
        if !block {
            // GL_UNIFORM_NAME_LENGTH isn't exposed by WebGL 2.
            if !matches!(pname, 0x8a37 | 0x8a38 | 0x8a3a..=0x8a3e) {
                return Err(GlError(0x0500).into());
            }
            unsafe { (api.properties)(program, 1, &index, pname, &mut value) };
        } else {
            match pname {
                0x8a41 => {
                    let mut data = vec![0u8; 4100];
                    let mut size = 0;
                    unsafe {
                        (api.block_name)(program, index, 4096, &mut size, data[4..].as_mut_ptr().cast());
                    }
                    self.check_error()?;
                    if !(0..4096).contains(&size) {
                        return Err(GlError(0x0505).into());
                    }
                    data[..4].copy_from_slice(&size.to_le_bytes());
                    return Ok(data);
                }
                0x8a43 => {
                    // ACTIVE_UNIFORM_INDICES has no buffer-length parameter. Query
                    // the linked block's count first, with no intervening relink.
                    unsafe { (api.block_property)(program, index, 0x8a42, &mut value) };
                    self.check_error()?;
                    if !(0..=1024).contains(&value) {
                        return Err(GlError(0x0505).into());
                    }
                    let mut data = vec![0u8; 4100];
                    data[..4].copy_from_slice(&value.to_le_bytes());
                    if value > 0 {
                        let mut indices = vec![0i32; value as usize];
                        unsafe { (api.block_property)(program, index, pname, indices.as_mut_ptr()) };
                        self.check_error()?;
                        for (dst, src) in data[4..].chunks_exact_mut(4).zip(indices) {
                            dst.copy_from_slice(&src.to_le_bytes());
                        }
                    }
                    return Ok(data);
                }
                0x8a3f | 0x8a40 | 0x8a42 | 0x8a44 | 0x8a46 => unsafe {
                    (api.block_property)(program, index, pname, &mut value);
                },
                _ => return Err(GlError(0x0500).into()),
            }
        }
        self.check_error()?;
        Ok(value.to_le_bytes().to_vec())
    }

    pub(crate) fn uniform_block_binding(&self, id: u32, index: u32, binding: u32) -> Result<()> {
        let (api, program) = self.block_program(id)?;
        unsafe { (api.binding)(program, index, binding) };
        self.check_error()
    }

    pub(crate) fn uniform_buffer(&mut self, index: u32, id: u32, range: Option<(u32, u32)>) -> Result<()> {
        let api = self.feedback.as_ref().ok_or(GlError(0x0502))?;
        let native = if id == 0 {
            0
        } else {
            let buffer = self.buffers.get(&id).ok_or(GlError(0x0502))?;
            if buffer.target == 0x8893 {
                return Err(GlError(0x0502).into());
            }
            buffer.native
        };
        if let Some((offset, size)) = range {
            let blocks = self.uniform_blocks.as_ref().ok_or(GlError(0x0502))?;
            if offset > i32::MAX as u32 || size == 0 || size > i32::MAX as u32 {
                return Err(GlError(0x0501).into());
            }
            unsafe { (blocks.bind_range)(0x8a11, index, native, offset as isize, size as isize) };
        } else {
            unsafe { (api.bind_base)(0x8a11, index, native) };
        }
        self.check_error()?;
        if let Some(buffer) = self.buffers.get_mut(&id) {
            buffer.target = 0x8892;
        }
        Ok(())
    }
}
