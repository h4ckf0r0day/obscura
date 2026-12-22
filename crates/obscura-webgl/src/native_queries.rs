use super::*;

impl Context {
    pub(crate) fn parameter(&self, pname: u32) -> Result<Vec<u8>> {
        let (kind, count) = match pname {
            0x1f00..=0x1f02 | 0x8b8c => (4u32, 0usize),
            0x0c22 | 0x8005 => (2, 4),
            0x846d | 0x846e | 0x0b70 => (2, 2),
            0x0b21 | 0x0b73 | 0x8038 | 0x2a00 | 0x80aa => (2, 1),
            0x0c23 => (3, 4),
            0x0be2 | 0x0b44 | 0x0b71 | 0x0c11 | 0x0b90 | 0x0bd0 | 0x8037 | 0x809e | 0x80a0
            | 0x0b72 | 0x8dfa | 0x80ab => (3, 1),
            0x0ba2 | 0x0c10 => (1, 4),
            0x0d3a => (1, 2),
            0x0d33
            | 0x851c
            | 0x84e8
            | 0x8869
            | 0x8dfb..=0x8dfd
            | 0x8b4d
            | 0x8b4c
            | 0x8872
            | 0x0d50
            | 0x0d52..=0x0d57
            | 0x80a8
            | 0x80a9
            | 0x0d05
            | 0x0cf5
            | 0x84e0
            | 0x0b46
            | 0x0b45
            | 0x0b74
            | 0x80c8..=0x80cb
            | 0x8009
            | 0x883d
            | 0x0b91..=0x0b98
            | 0x8800..=0x8803
            | 0x8ca3..=0x8ca5 => (1, 1),
            _ => return Err(GlError(0x0500).into()),
        };
        let mut reply = vec![0; 264];
        reply[..4].copy_from_slice(&kind.to_le_bytes());
        reply[4..8].copy_from_slice(&(count as u32).to_le_bytes());
        match kind {
            1 => {
                let mut values = [0i32; 4];
                unsafe {
                    (self.query_api.integers)(pname, values.as_mut_ptr());
                }
                self.check_error()?;
                if pname == 0x0d55 && !self.alpha && self.current_framebuffer == 0 {
                    values[0] = 0;
                }
                if matches!(pname, 0x0d33 | 0x851c | 0x84e8 | 0x0d3a) {
                    for value in &mut values[..count] {
                        *value = (*value).min(4096);
                    }
                }
                for (i, value) in values[..count].iter().enumerate() {
                    reply[8 + i * 4..12 + i * 4].copy_from_slice(&value.to_le_bytes());
                }
            }
            2 => {
                let mut values = [0f32; 4];
                unsafe {
                    (self.query_api.floats)(pname, values.as_mut_ptr());
                }
                self.check_error()?;
                for (i, value) in values[..count].iter().enumerate() {
                    reply[8 + i * 4..12 + i * 4].copy_from_slice(&value.to_le_bytes());
                }
            }
            3 => {
                let mut values = [0u8; 4];
                unsafe {
                    (self.query_api.booleans)(pname, values.as_mut_ptr());
                }
                self.check_error()?;
                if pname == 0x0c23 && !self.alpha {
                    values[3] = u8::from(self.color_write_mask[3]);
                }
                for (i, value) in values[..count].iter().enumerate() {
                    reply[8 + i * 4..12 + i * 4]
                        .copy_from_slice(&u32::from(*value != 0).to_le_bytes());
                }
            }
            _ => {
                let pointer = unsafe { (self.query_api.string)(pname) };
                self.check_error()?;
                ensure!(!pointer.is_null(), "missing native graphics string");
                let value = unsafe { CStr::from_ptr(pointer.cast()) }.to_bytes();
                if value.len() > 256 {
                    return Err(GlError(0x0505).into());
                }
                reply[4..8].copy_from_slice(&(value.len() as u32).to_le_bytes());
                reply[8..8 + value.len()].copy_from_slice(value);
            }
        }
        Ok(reply)
    }

    pub(crate) fn attrib_location(&self, id: u32, name: &str) -> Result<i32> {
        let native = self
            .programs
            .get(&id)
            .context("unknown program handle")?
            .native;
        let name = CString::new(name)?;
        let result = unsafe { (self.query_api.attrib_location)(native, name.as_ptr()) };
        self.check_error()?;
        Ok(result)
    }
    pub(crate) fn query_uniform_location(&self, id: u32, name: &str) -> Result<i32> {
        let native = self
            .programs
            .get(&id)
            .context("unknown program handle")?
            .native;
        let name = CString::new(name)?;
        let result = unsafe { (self.program_api.uniform_location)(native, name.as_ptr()) };
        self.check_error()?;
        Ok(result)
    }
    pub(crate) fn program_parameter(&self, id: u32, pname: u32) -> Result<i32> {
        if !matches!(pname, 0x8b80 | 0x8b82..=0x8b8a) {
            return Err(GlError(0x0500).into());
        }
        let native = self
            .programs
            .get(&id)
            .context("unknown program handle")?
            .native;
        let mut value = 0;
        unsafe {
            (self.program_api.query)(native, pname, &mut value);
        }
        self.check_error()?;
        Ok(value)
    }
    pub(crate) fn shader_parameter(&self, id: u32, pname: u32) -> Result<i32> {
        if !matches!(pname, 0x8b4f | 0x8b80 | 0x8b81 | 0x8b84 | 0x8b88) {
            return Err(GlError(0x0500).into());
        }
        let native = self
            .shaders
            .get(&id)
            .context("unknown shader handle")?
            .native;
        let mut value = 0;
        unsafe {
            (self.shader_api.query)(native, pname, &mut value);
        }
        self.check_error()?;
        Ok(value)
    }
    pub(crate) fn active_info(&self, id: u32, index: u32, uniform: bool) -> Result<Vec<u8>> {
        let native = self
            .programs
            .get(&id)
            .context("unknown program handle")?
            .native;
        let limit = self.program_parameter(id, if uniform { 0x8b87 } else { 0x8b8a })?;
        if limit > 257 {
            return Err(GlError(0x0505).into());
        }
        let (mut length, mut size, mut kind) = (0, 0, 0);
        let mut name = [0u8; 257];
        unsafe {
            (if uniform {
                self.query_api.active_uniform
            } else {
                self.query_api.active_attrib
            })(
                native,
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
            "invalid native reflection length"
        );
        let mut reply = vec![0; 268];
        reply[..4].copy_from_slice(&size.to_le_bytes());
        reply[4..8].copy_from_slice(&kind.to_le_bytes());
        reply[8..12].copy_from_slice(&length.to_le_bytes());
        reply[12..12 + length as usize].copy_from_slice(&name[..length as usize]);
        Ok(reply)
    }
    pub(crate) fn shader_precision(&self, shader: u32, precision: u32) -> Result<Vec<u8>> {
        let mut range = [0i32; 2];
        let mut value = 0i32;
        unsafe {
            (self.query_api.precision)(shader, precision, range.as_mut_ptr(), &mut value);
        }
        self.check_error()?;
        Ok(range
            .into_iter()
            .chain([value])
            .flat_map(i32::to_le_bytes)
            .collect())
    }
    pub(crate) fn uniform_float(
        &self,
        id: u32,
        name: &str,
        components: u32,
        value: &[f32],
    ) -> Result<()> {
        ensure!(
            (1..=4).contains(&components)
                && !value.is_empty()
                && value.len() <= 4096
                && value.len().is_multiple_of(components as usize),
            "invalid float uniform payload"
        );
        let location = self.uniform_location(id, name)?;
        unsafe {
            (self.query_api.uniform_float[components as usize - 1])(
                location,
                (value.len() / components as usize) as i32,
                value.as_ptr(),
            );
        }
        self.check_error()
    }
    pub(crate) fn uniform_int(
        &self,
        id: u32,
        name: &str,
        components: u32,
        value: &[i32],
    ) -> Result<()> {
        ensure!(
            (1..=4).contains(&components)
                && !value.is_empty()
                && value.len() <= 4096
                && value.len().is_multiple_of(components as usize),
            "invalid integer uniform payload"
        );
        let location = self.uniform_location(id, name)?;
        unsafe {
            (self.query_api.uniform_int[components as usize - 1])(
                location,
                (value.len() / components as usize) as i32,
                value.as_ptr(),
            );
        }
        self.check_error()
    }
    pub(crate) fn set_clear_color(&self, color: [f32; 4]) -> Result<()> {
        unsafe {
            (self.clear_color)(color[0], color[1], color[2], color[3]);
        }
        self.check_error()
    }
    pub(crate) fn clear_mask(&self, mask: u32) -> Result<()> {
        self.validate_framebuffer_access()?;
        unsafe {
            (self.clear_buffer)(mask);
        }
        self.check_error()
    }
    pub(crate) fn depth_clear_value(&self, value: f32) -> Result<()> {
        unsafe {
            (self.depth_api.clear)(value);
        }
        self.check_error()
    }
    pub(crate) fn read_pixels_rect(
        &self,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        ensure!(
            width <= 4096 && height <= 4096,
            "readback dimensions exceed budget"
        );
        self.validate_framebuffer_access()?;
        let mut pixels = vec![0; width as usize * height as usize * 4];
        unsafe {
            (self.read)(
                x,
                y,
                width as i32,
                height as i32,
                0x1908,
                0x1401,
                pixels.as_mut_ptr().cast(),
            );
        }
        self.check_error()?;
        Ok(pixels)
    }
    pub(crate) fn reset_drawing_buffer(&mut self) -> Result<()> {
        let mut color = [0.; 4];
        let mut depth = 0.;
        let mut stencil = 0;
        let mut color_mask = [0; 4];
        let mut depth_mask = 0;
        let mut scissor = 0;
        let mut front = 0;
        let mut back = 0;
        unsafe {
            (self.query_api.floats)(0x0c22, color.as_mut_ptr());
            (self.query_api.floats)(0x0b73, &mut depth);
            (self.query_api.integers)(0x0b91, &mut stencil);
            (self.query_api.booleans)(0x0c23, color_mask.as_mut_ptr());
            (self.query_api.booleans)(0x0b72, &mut depth_mask);
            (self.query_api.booleans)(0x0c11, &mut scissor);
            (self.query_api.integers)(0x0b98, &mut front);
            (self.query_api.integers)(0x8ca5, &mut back);
        }
        self.check_error()?;
        let framebuffer = self.current_framebuffer;
        self.bind_framebuffer(0)?;
        unsafe {
            (self.disable)(0x0c11);
            (self.raster_api.color_mask)(1, 1, 1, 1);
            (self.depth_api.mask)(1);
            (self.query_api.stencil_mask)(0x0408, u32::MAX);
            (self.clear_color)(0., 0., 0., if self.alpha { 0. } else { 1. });
            (self.depth_api.clear)(1.);
            (self.query_api.clear_stencil)(0);
            (self.clear_buffer)(0x4000 | 0x0100 | 0x0400);
        }
        let cleared = self.check_error();
        unsafe {
            if scissor != 0 {
                (self.enable)(0x0c11);
            }
            (self.raster_api.color_mask)(
                color_mask[0],
                color_mask[1],
                color_mask[2],
                color_mask[3],
            );
            (self.depth_api.mask)(depth_mask);
            (self.query_api.stencil_mask)(0x0404, front as u32);
            (self.query_api.stencil_mask)(0x0405, back as u32);
            (self.clear_color)(color[0], color[1], color[2], color[3]);
            (self.depth_api.clear)(depth);
            (self.query_api.clear_stencil)(stencil);
        }
        self.bind_framebuffer(framebuffer)?;
        self.check_error()?;
        cleared
    }
    pub(crate) fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        ensure!(
            (1..=4096).contains(&width) && (1..=4096).contains(&height),
            "invalid drawing buffer resize"
        );
        if self.stencil_drawing_buffer.is_some() {
            let replacement = self.allocate_stencil_drawing_buffer(width, height)?;
            let old = self.stencil_drawing_buffer.replace(replacement).unwrap();
            if let Err(error) = self.bind_framebuffer(self.current_framebuffer) {
                let failed = self.stencil_drawing_buffer.replace(old).unwrap();
                let restored = self.bind_framebuffer(self.current_framebuffer);
                self.delete_stencil_drawing_buffer(&failed);
                restored?;
                return Err(error);
            }
            self.delete_stencil_drawing_buffer(&old);
            self.width = width;
            self.height = height;
            self.byte_len = width as usize * height as usize * 4;
            return self.reset_drawing_buffer()
                .map_err(|error| anyhow::anyhow!("initialize resized drawing buffer: {error}"));
        }
        let old = self._session.surface;
        let surface = unsafe {
            (self.create_surface)(
                self._session.display,
                self.config,
                [
                    0x3057,
                    width as i32,
                    0x3056,
                    height as i32,
                    ROBUST_INIT,
                    1,
                    NONE,
                ]
                .as_ptr(),
            )
        };
        ensure!(!surface.is_null(), "drawing buffer allocation failed");
        let bound = unsafe {
            (self._session.make_current)(
                self._session.display,
                surface,
                surface,
                self._session.context,
            )
        };
        if bound == 0 {
            unsafe {
                (self._session.destroy_surface)(self._session.display, surface);
            }
            anyhow::bail!("bind resized drawing buffer failed");
        }
        self._session.surface = surface;
        unsafe {
            (self._session.destroy_surface)(self._session.display, old);
        }
        self.width = width;
        self.height = height;
        self.byte_len = width as usize * height as usize * 4;
        // Once the surface changes, a failed initialization must close the session.
        self.reset_drawing_buffer()
            .map_err(|error| anyhow::anyhow!("initialize resized drawing buffer: {error}"))
    }
}
