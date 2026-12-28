//! ARM64 NEON-accelerated pixel kernels for `obscura-render` (with bit-exact
//! portable scalar fallbacks on non-`aarch64` targets).
//!
//! Strictly gated behind `#[cfg(feature = "paint")]` so layout-only builds
//! compile zero pixel/SIMD code. All `unsafe` SIMD intrinsics are isolated to
//! this module with explicit `# Safety` invariants and exhaustive unit tests
//! proving bit-for-bit equivalence against the portable scalar reference.

/// Maximum symmetric single-pass box radius for which the 31-bit fixed-point
/// reciprocal (`sqdmulh` / `(n * m31) >> 31`) is mathematically bit-exact
/// against `(sum + radius) / (2 * radius + 1)` for all 8-bit inputs.
///
/// Proof: for window `W = 2r + 1`, `N_max = 255 * W + r` and
/// `M31 = ceil(2^31 / W)`. Bit-exactness holds whenever
/// `N_max * (W - 1) < 2^31`. At `r = 1447` (`W = 2895`),
/// `N_max * (W - 1) = 739_672 * 2894 = 2_140_610_768 < 2_147_483_648`.
const MAX_FIXED_POINT_BLUR_RADIUS: usize = 1447;

#[inline]
const fn div255_trunc_u16(prod: u16) -> u8 {
    // Exact floor(prod / 255) for all prod = c * a in 0..=65_025.
    let t = prod + 1;
    ((t + (t >> 8)) >> 8) as u8
}

#[inline]
const fn div255_round_u16(prod: u16) -> u8 {
    // Exact floor((prod + 127) / 255) for all prod = c * a in 0..=65_025.
    let t = prod + 128;
    ((t + (t >> 8)) >> 8) as u8
}

/// Premultiply straight RGBA8 pixels in-place using truncating division
/// `(c * a) / 255` (matching `raster_to_pixmap`).
///
/// Leaves alpha channels and any trailing `rgba.len() % 4` bytes untouched.
pub(crate) fn premultiply_rgba8_trunc(rgba: &mut [u8]) {
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is mandatory on all AArch64 targets.
        unsafe { premultiply_rgba8_trunc_neon(rgba) };
    }
    #[cfg(target_arch = "x86_64")]
    {
        crate::simd_x86::premultiply_rgba8_trunc(rgba);
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        premultiply_rgba8_trunc_scalar(rgba);
    }
}

/// Premultiply straight RGBA8 pixels in-place using rounded division
/// `(c * a + 127) / 255` (matching `paint_canvas_surface`).
///
/// Leaves alpha channels and any trailing `rgba.len() % 4` bytes untouched.
pub(crate) fn premultiply_rgba8_round(rgba: &mut [u8]) {
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is mandatory on all AArch64 targets.
        unsafe { premultiply_rgba8_round_neon(rgba) };
    }
    #[cfg(target_arch = "x86_64")]
    {
        crate::simd_x86::premultiply_rgba8_round(rgba);
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        premultiply_rgba8_round_scalar(rgba);
    }
}

pub(crate) fn premultiply_rgba8_trunc_scalar(rgba: &mut [u8]) {
    for pixel in rgba.chunks_exact_mut(4) {
        let a = u16::from(pixel[3]);
        pixel[0] = div255_trunc_u16(u16::from(pixel[0]) * a);
        pixel[1] = div255_trunc_u16(u16::from(pixel[1]) * a);
        pixel[2] = div255_trunc_u16(u16::from(pixel[2]) * a);
    }
}

pub(crate) fn premultiply_rgba8_round_scalar(rgba: &mut [u8]) {
    for pixel in rgba.chunks_exact_mut(4) {
        let a = u16::from(pixel[3]);
        pixel[0] = div255_round_u16(u16::from(pixel[0]) * a);
        pixel[1] = div255_round_u16(u16::from(pixel[1]) * a);
        pixel[2] = div255_round_u16(u16::from(pixel[2]) * a);
    }
}

/// # Safety
/// Must only be called on AArch64 targets where the mandatory NEON extension is
/// present. All pointer arithmetic stays strictly within `rgba.len()`.
#[cfg(target_arch = "aarch64")]
unsafe fn premultiply_rgba8_trunc_neon(rgba: &mut [u8]) {
    use std::arch::aarch64::*;

    let ones = vdupq_n_u16(1);
    let pixel_count = rgba.len() / 4;
    let mut p = 0usize;

    while p + 16 <= pixel_count {
        // SAFETY: `p + 16 <= rgba.len() / 4`, so `p * 4 + 64 <= rgba.len()`.
        let ptr = unsafe { rgba.as_mut_ptr().add(p * 4) };
        let mut px = unsafe { vld4q_u8(ptr) };
        let a_lo = vget_low_u8(px.3);
        let a_hi = vget_high_u8(px.3);

        macro_rules! mul_div255_trunc {
            ($chan:expr) => {{
                let lo = vaddq_u16(vmull_u8(vget_low_u8($chan), a_lo), ones);
                let hi = vaddq_u16(vmull_u8(vget_high_u8($chan), a_hi), ones);
                let lo_res = vshrn_n_u16(vaddq_u16(lo, vshrq_n_u16(lo, 8)), 8);
                let hi_res = vshrn_n_u16(vaddq_u16(hi, vshrq_n_u16(hi, 8)), 8);
                vcombine_u8(lo_res, hi_res)
            }};
        }

        px.0 = mul_div255_trunc!(px.0);
        px.1 = mul_div255_trunc!(px.1);
        px.2 = mul_div255_trunc!(px.2);
        // SAFETY: `ptr` points to 64 valid writable bytes within `rgba`.
        unsafe { vst4q_u8(ptr, px) };
        p += 16;
    }

    premultiply_rgba8_trunc_scalar(&mut rgba[p * 4..]);
}

/// # Safety
/// Must only be called on AArch64 targets where the mandatory NEON extension is
/// present. All pointer arithmetic stays strictly within `rgba.len()`.
#[cfg(target_arch = "aarch64")]
unsafe fn premultiply_rgba8_round_neon(rgba: &mut [u8]) {
    use std::arch::aarch64::*;

    let bias = vdupq_n_u16(128);
    let pixel_count = rgba.len() / 4;
    let mut p = 0usize;

    while p + 16 <= pixel_count {
        // SAFETY: `p + 16 <= rgba.len() / 4`, so `p * 4 + 64 <= rgba.len()`.
        let ptr = unsafe { rgba.as_mut_ptr().add(p * 4) };
        let mut px = unsafe { vld4q_u8(ptr) };
        let a_lo = vget_low_u8(px.3);
        let a_hi = vget_high_u8(px.3);

        macro_rules! mul_div255_round {
            ($chan:expr) => {{
                let lo = vaddq_u16(vmull_u8(vget_low_u8($chan), a_lo), bias);
                let hi = vaddq_u16(vmull_u8(vget_high_u8($chan), a_hi), bias);
                let lo_res = vshrn_n_u16(vaddq_u16(lo, vshrq_n_u16(lo, 8)), 8);
                let hi_res = vshrn_n_u16(vaddq_u16(hi, vshrq_n_u16(hi, 8)), 8);
                vcombine_u8(lo_res, hi_res)
            }};
        }

        px.0 = mul_div255_round!(px.0);
        px.1 = mul_div255_round!(px.1);
        px.2 = mul_div255_round!(px.2);
        // SAFETY: `ptr` points to 64 valid writable bytes within `rgba`.
        unsafe { vst4q_u8(ptr, px) };
        p += 16;
    }

    premultiply_rgba8_round_scalar(&mut rgba[p * 4..]);
}

/// Apply a 3-pass separable symmetric box blur (`window = 2 * radius + 1`)
/// with zero-padding outside image bounds to a 1-channel `u8` alpha mask.
///
/// Accumulates running sums in `u32` (overflow-free for any bounded shadow
/// radius) and uses bit-exact fixed-point division matching
/// `((sum + radius) / (2 * radius + 1)) as u8`.
pub(crate) fn box_blur_alpha_3pass(alpha: &mut [u8], width: usize, height: usize, radius: usize) {
    if width == 0 || height == 0 || radius == 0 {
        return;
    }
    let Some(expected_len) = width.checked_mul(height) else {
        return;
    };
    if alpha.len() < expected_len {
        return;
    }
    let buf = &mut alpha[..expected_len];
    let mut scratch = vec![0u8; expected_len];

    for _ in 0..3 {
        box_blur_h_pass(buf, &mut scratch, width, height, radius);
        box_blur_v_pass(&scratch, buf, width, height, radius);
    }
}

#[inline]
pub(crate) fn fixed_point_m31(win: usize) -> Option<u32> {
    let radius = win / 2;
    if radius <= MAX_FIXED_POINT_BLUR_RADIUS && win >= 3 {
        Some((1u64 << 31).div_ceil(win as u64) as u32)
    } else {
        None
    }
}

#[inline]
fn divide_window_u32(sum: u32, half: u32, win: u32, m31: Option<u32>) -> u8 {
    let num = sum + half;
    match m31 {
        Some(m) => ((u64::from(num) * u64::from(m)) >> 31) as u8,
        None => (num / win) as u8,
    }
}

fn box_blur_h_pass(src: &[u8], dst: &mut [u8], width: usize, height: usize, radius: usize) {
    let win = (radius * 2 + 1) as u32;
    let half = radius as u32;
    let m31 = fixed_point_m31(radius * 2 + 1);
    let init_end = radius.min(width - 1);

    for y in 0..height {
        let row_off = y * width;
        let srow = &src[row_off..row_off + width];
        let drow = &mut dst[row_off..row_off + width];

        let mut sum: u32 = 0;
        for &v in &srow[..=init_end] {
            sum += u32::from(v);
        }

        if width > radius * 2 + 1 {
            // 3-phase branchless sliding window for the common case.
            let mid_end = width - radius - 1;
            for x in 0..radius {
                drow[x] = divide_window_u32(sum, half, win, m31);
                sum += u32::from(srow[x + radius + 1]);
            }
            for x in radius..mid_end {
                drow[x] = divide_window_u32(sum, half, win, m31);
                sum = sum + u32::from(srow[x + radius + 1]) - u32::from(srow[x - radius]);
            }
            for x in mid_end..width {
                drow[x] = divide_window_u32(sum, half, win, m31);
                sum -= u32::from(srow[x - radius]);
            }
        } else {
            // Narrow-row general path (`width <= 2 * radius + 1`).
            for x in 0..width {
                drow[x] = divide_window_u32(sum, half, win, m31);
                if x + radius + 1 < width {
                    sum += u32::from(srow[x + radius + 1]);
                }
                if x >= radius {
                    sum -= u32::from(srow[x - radius]);
                }
            }
        }
    }
}

fn box_blur_v_pass(src: &[u8], dst: &mut [u8], width: usize, height: usize, radius: usize) {
    #[cfg(target_arch = "aarch64")]
    {
        if let Some(m31) = fixed_point_m31(radius * 2 + 1) {
            // SAFETY: NEON is mandatory on AArch64; `src` and `dst` have length
            // `width * height` enforced by `box_blur_alpha_3pass` and tests.
            unsafe { box_blur_v_pass_neon(src, dst, width, height, radius, m31) };
            return;
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        if let Some(m31) = fixed_point_m31(radius * 2 + 1) {
            crate::simd_x86::box_blur_v_pass(src, dst, width, height, radius, m31);
            return;
        }
    }
    box_blur_v_pass_scalar(src, dst, width, height, radius);
}

fn box_blur_v_pass_scalar(src: &[u8], dst: &mut [u8], width: usize, height: usize, radius: usize) {
    box_blur_v_columns_scalar(src, dst, width, height, radius, 0, width);
}

pub(crate) fn box_blur_v_columns_scalar(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
    x_start: usize,
    x_end: usize,
) {
    let win = (radius * 2 + 1) as u32;
    let half = radius as u32;
    let m31 = fixed_point_m31(radius * 2 + 1);
    let init_end = radius.min(height - 1);

    for x in x_start..x_end {
        let mut sum: u32 = 0;
        for y in 0..=init_end {
            sum += u32::from(src[y * width + x]);
        }
        for y in 0..height {
            dst[y * width + x] = divide_window_u32(sum, half, win, m31);
            if y + radius + 1 < height {
                sum += u32::from(src[(y + radius + 1) * width + x]);
            }
            if y >= radius {
                sum -= u32::from(src[(y - radius) * width + x]);
            }
        }
    }
}

/// # Safety
/// Must only be called on AArch64 targets where NEON is mandatory, with
/// `src.len() >= width * height`, `dst.len() >= width * height`, and `m31`
/// computed by `fixed_point_m31(radius * 2 + 1)`.
#[cfg(target_arch = "aarch64")]
unsafe fn box_blur_v_pass_neon(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
    m31: u32,
) {
    use std::arch::aarch64::*;

    debug_assert!(src.len() >= width * height);
    debug_assert!(dst.len() >= width * height);

    let init_end = radius.min(height - 1);
    let v_half = vdupq_n_u32(radius as u32);
    let v_m31 = vdupq_n_s32(m31 as i32);
    let src_ptr = src.as_ptr();
    let dst_ptr = dst.as_mut_ptr();

    let mut x = 0usize;
    while x + 16 <= width {
        let mut s0 = vdupq_n_u32(0);
        let mut s1 = vdupq_n_u32(0);
        let mut s2 = vdupq_n_u32(0);
        let mut s3 = vdupq_n_u32(0);

        for y in 0..=init_end {
            // SAFETY: `y < height` and `x + 16 <= width`, so `y * width + x + 16 <= src.len()`.
            let v = unsafe { vld1q_u8(src_ptr.add(y * width + x)) };
            let lo = vmovl_u8(vget_low_u8(v));
            let hi = vmovl_u8(vget_high_u8(v));
            s0 = vaddw_u16(s0, vget_low_u16(lo));
            s1 = vaddw_u16(s1, vget_high_u16(lo));
            s2 = vaddw_u16(s2, vget_low_u16(hi));
            s3 = vaddw_u16(s3, vget_high_u16(hi));
        }

        for y in 0..height {
            let q0 = vreinterpretq_u32_s32(vqdmulhq_s32(
                vreinterpretq_s32_u32(vaddq_u32(s0, v_half)),
                v_m31,
            ));
            let q1 = vreinterpretq_u32_s32(vqdmulhq_s32(
                vreinterpretq_s32_u32(vaddq_u32(s1, v_half)),
                v_m31,
            ));
            let q2 = vreinterpretq_u32_s32(vqdmulhq_s32(
                vreinterpretq_s32_u32(vaddq_u32(s2, v_half)),
                v_m31,
            ));
            let q3 = vreinterpretq_u32_s32(vqdmulhq_s32(
                vreinterpretq_s32_u32(vaddq_u32(s3, v_half)),
                v_m31,
            ));
            let u16_lo = vcombine_u16(vmovn_u32(q0), vmovn_u32(q1));
            let u16_hi = vcombine_u16(vmovn_u32(q2), vmovn_u32(q3));
            let out = vcombine_u8(vmovn_u16(u16_lo), vmovn_u16(u16_hi));
            // SAFETY: `y < height` and `x + 16 <= width`, so `y * width + x + 16 <= dst.len()`.
            unsafe { vst1q_u8(dst_ptr.add(y * width + x), out) };

            let add_y = y + radius + 1;
            if add_y < height {
                // SAFETY: `add_y < height` and `x + 16 <= width`.
                let v = unsafe { vld1q_u8(src_ptr.add(add_y * width + x)) };
                let lo = vmovl_u8(vget_low_u8(v));
                let hi = vmovl_u8(vget_high_u8(v));
                s0 = vaddw_u16(s0, vget_low_u16(lo));
                s1 = vaddw_u16(s1, vget_high_u16(lo));
                s2 = vaddw_u16(s2, vget_low_u16(hi));
                s3 = vaddw_u16(s3, vget_high_u16(hi));
            }
            if y >= radius {
                let sub_y = y - radius;
                // SAFETY: `sub_y < height` and `x + 16 <= width`.
                let v = unsafe { vld1q_u8(src_ptr.add(sub_y * width + x)) };
                let lo = vmovl_u8(vget_low_u8(v));
                let hi = vmovl_u8(vget_high_u8(v));
                s0 = vsubw_u16(s0, vget_low_u16(lo));
                s1 = vsubw_u16(s1, vget_high_u16(lo));
                s2 = vsubw_u16(s2, vget_low_u16(hi));
                s3 = vsubw_u16(s3, vget_high_u16(hi));
            }
        }
        x += 16;
    }

    if x < width {
        box_blur_v_columns_scalar(src, dst, width, height, radius, x, width);
    }
}

/// Tint a cropped window `(pad_x, pad_y, out_w, out_h)` of a blurred `u8` alpha
/// mask with straight `color` and an element cutout `cutout_mask`, writing
/// premultiplied RGBA8 pixels into `out_rgba`.
///
/// Guarantees the `tiny-skia` premultiplied invariant `out_r, out_g, out_b <= out_a`
/// for every pixel.
#[allow(clippy::too_many_arguments)]
pub(crate) fn tint_shadow_alpha_to_premul_rgba(
    blurred_mask: &[u8],
    mask_w: usize,
    pad_x: usize,
    pad_y: usize,
    cutout_mask: &[u8],
    out_w: usize,
    out_h: usize,
    color: [u8; 4],
    out_rgba: &mut [u8],
) {
    if out_w == 0 || out_h == 0 {
        return;
    }
    let Some(out_pixels) = out_w.checked_mul(out_h) else {
        return;
    };
    let Some(out_bytes) = out_pixels.checked_mul(4) else {
        return;
    };
    let Some(max_mask_end) = pad_y
        .checked_add(out_h)
        .and_then(|end_y| end_y.checked_sub(1))
        .and_then(|last_y| last_y.checked_mul(mask_w))
        .and_then(|row_off| row_off.checked_add(pad_x))
        .and_then(|col_off| col_off.checked_add(out_w))
    else {
        return;
    };
    if blurred_mask.len() < max_mask_end
        || cutout_mask.len() < out_pixels
        || out_rgba.len() < out_bytes
    {
        return;
    }

    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is mandatory on AArch64 and all slice bounds were
        // validated above.
        unsafe {
            tint_shadow_alpha_to_premul_rgba_neon(
                blurred_mask,
                mask_w,
                pad_x,
                pad_y,
                cutout_mask,
                out_w,
                out_h,
                color,
                out_rgba,
            );
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        crate::simd_x86::tint_shadow_alpha_to_premul_rgba(
            blurred_mask,
            mask_w,
            pad_x,
            pad_y,
            cutout_mask,
            out_w,
            out_h,
            color,
            out_rgba,
        );
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        tint_shadow_alpha_to_premul_rgba_scalar(
            blurred_mask,
            mask_w,
            pad_x,
            pad_y,
            cutout_mask,
            out_w,
            out_h,
            color,
            out_rgba,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn tint_shadow_row_scalar(
    blur_row: &[u8],
    cutout_row: &[u8],
    out_row: &mut [u8],
    color: [u8; 4],
) {
    let cr = u16::from(color[0]);
    let cg = u16::from(color[1]);
    let cb = u16::from(color[2]);
    let ca = u16::from(color[3]);

    for ((&b, &m), px) in blur_row
        .iter()
        .zip(cutout_row.iter())
        .zip(out_row.chunks_exact_mut(4))
    {
        let cov = u16::from(div255_round_u16(u16::from(b) * u16::from(m)));
        let out_a = div255_round_u16(cov * ca);
        let a16 = u16::from(out_a);
        px[0] = div255_round_u16(cr * a16);
        px[1] = div255_round_u16(cg * a16);
        px[2] = div255_round_u16(cb * a16);
        px[3] = out_a;
    }
}

#[cfg(any(not(any(target_arch = "aarch64", target_arch = "x86_64")), test))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn tint_shadow_alpha_to_premul_rgba_scalar(
    blurred_mask: &[u8],
    mask_w: usize,
    pad_x: usize,
    pad_y: usize,
    cutout_mask: &[u8],
    out_w: usize,
    out_h: usize,
    color: [u8; 4],
    out_rgba: &mut [u8],
) {
    for y in 0..out_h {
        let blur_start = (pad_y + y) * mask_w + pad_x;
        let cut_start = y * out_w;
        let out_start = cut_start * 4;
        tint_shadow_row_scalar(
            &blurred_mask[blur_start..blur_start + out_w],
            &cutout_mask[cut_start..cut_start + out_w],
            &mut out_rgba[out_start..out_start + out_w * 4],
            color,
        );
    }
}

/// # Safety
/// Must only be called on AArch64 targets with all slice lengths validated by
/// `tint_shadow_alpha_to_premul_rgba`.
#[cfg(target_arch = "aarch64")]
#[allow(clippy::too_many_arguments)]
unsafe fn tint_shadow_alpha_to_premul_rgba_neon(
    blurred_mask: &[u8],
    mask_w: usize,
    pad_x: usize,
    pad_y: usize,
    cutout_mask: &[u8],
    out_w: usize,
    out_h: usize,
    color: [u8; 4],
    out_rgba: &mut [u8],
) {
    use std::arch::aarch64::*;

    let bias = vdupq_n_u16(128);
    let cr = vdup_n_u8(color[0]);
    let cg = vdup_n_u8(color[1]);
    let cb = vdup_n_u8(color[2]);
    let ca = vdup_n_u8(color[3]);

    macro_rules! mul_u8x16_div255_round {
        ($a:expr, $b_lo:expr, $b_hi:expr) => {{
            let lo = vaddq_u16(vmull_u8(vget_low_u8($a), $b_lo), bias);
            let hi = vaddq_u16(vmull_u8(vget_high_u8($a), $b_hi), bias);
            let lo_res = vshrn_n_u16(vaddq_u16(lo, vshrq_n_u16(lo, 8)), 8);
            let hi_res = vshrn_n_u16(vaddq_u16(hi, vshrq_n_u16(hi, 8)), 8);
            vcombine_u8(lo_res, hi_res)
        }};
    }

    for y in 0..out_h {
        let blur_start = (pad_y + y) * mask_w + pad_x;
        let cut_start = y * out_w;
        let out_start = cut_start * 4;
        let blur_row = &blurred_mask[blur_start..blur_start + out_w];
        let cut_row = &cutout_mask[cut_start..cut_start + out_w];
        let out_row = &mut out_rgba[out_start..out_start + out_w * 4];

        let mut x = 0usize;
        while x + 16 <= out_w {
            // SAFETY: `x + 16 <= out_w`, so loads and stores stay strictly in bounds.
            let b = unsafe { vld1q_u8(blur_row.as_ptr().add(x)) };
            let m = unsafe { vld1q_u8(cut_row.as_ptr().add(x)) };
            let cov = mul_u8x16_div255_round!(b, vget_low_u8(m), vget_high_u8(m));
            let out_a = mul_u8x16_div255_round!(cov, ca, ca);
            let a_lo = vget_low_u8(out_a);
            let a_hi = vget_high_u8(out_a);
            let out_r = mul_u8x16_div255_round!(vcombine_u8(cr, cr), a_lo, a_hi);
            let out_g = mul_u8x16_div255_round!(vcombine_u8(cg, cg), a_lo, a_hi);
            let out_b = mul_u8x16_div255_round!(vcombine_u8(cb, cb), a_lo, a_hi);
            let packed = uint8x16x4_t(out_r, out_g, out_b, out_a);
            // SAFETY: `x * 4 + 64 <= out_w * 4 == out_row.len()`.
            unsafe { vst4q_u8(out_row.as_mut_ptr().add(x * 4), packed) };
            x += 16;
        }

        if x < out_w {
            tint_shadow_row_scalar(&blur_row[x..], &cut_row[x..], &mut out_row[x * 4..], color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiply_trunc_is_bit_exact_across_all_65536_channel_alpha_pairs() {
        let mut buf = Vec::with_capacity(256 * 256 * 4);
        let mut expected = Vec::with_capacity(256 * 256 * 4);
        for c in 0u16..=255 {
            for a in 0u16..=255 {
                let c8 = c as u8;
                let a8 = a as u8;
                let g8 = c8.wrapping_mul(3).wrapping_add(17);
                let b8 = c8.wrapping_mul(7).wrapping_add(53);
                buf.extend_from_slice(&[c8, g8, b8, a8]);
                expected.extend_from_slice(&[
                    ((u32::from(c8) * u32::from(a8)) / 255) as u8,
                    ((u32::from(g8) * u32::from(a8)) / 255) as u8,
                    ((u32::from(b8) * u32::from(a8)) / 255) as u8,
                    a8,
                ]);
            }
        }
        let mut scalar = buf.clone();
        premultiply_rgba8_trunc_scalar(&mut scalar);
        assert_eq!(scalar, expected, "scalar trunc must match exact (c*a)/255");

        premultiply_rgba8_trunc(&mut buf);
        assert_eq!(buf, expected, "dispatch/NEON trunc must match exact (c*a)/255");
    }

    #[test]
    fn premultiply_round_is_bit_exact_across_all_65536_channel_alpha_pairs() {
        let mut buf = Vec::with_capacity(256 * 256 * 4);
        let mut expected = Vec::with_capacity(256 * 256 * 4);
        for c in 0u16..=255 {
            for a in 0u16..=255 {
                let c8 = c as u8;
                let a8 = a as u8;
                let g8 = c8.wrapping_mul(5).wrapping_add(29);
                let b8 = c8.wrapping_mul(11).wrapping_add(71);
                buf.extend_from_slice(&[c8, g8, b8, a8]);
                expected.extend_from_slice(&[
                    ((u32::from(c8) * u32::from(a8) + 127) / 255) as u8,
                    ((u32::from(g8) * u32::from(a8) + 127) / 255) as u8,
                    ((u32::from(b8) * u32::from(a8) + 127) / 255) as u8,
                    a8,
                ]);
            }
        }
        let mut scalar = buf.clone();
        premultiply_rgba8_round_scalar(&mut scalar);
        assert_eq!(scalar, expected, "scalar round must match exact (c*a+127)/255");

        premultiply_rgba8_round(&mut buf);
        assert_eq!(buf, expected, "dispatch/NEON round must match exact (c*a+127)/255");
    }

    #[test]
    fn premultiply_handles_all_tail_lengths_and_preserves_trailing_bytes() {
        for pixels in [0usize, 1, 2, 3, 4, 7, 15, 16, 17, 31, 32, 33] {
            for extra in 0usize..=3 {
                let len = pixels * 4 + extra;
                let base: Vec<u8> = (0..len).map(|i| ((i * 37 + 19) & 0xff) as u8).collect();
                let tail_before = base[pixels * 4..].to_vec();

                let mut trunc_got = base.clone();
                let mut trunc_ref = base.clone();
                premultiply_rgba8_trunc(&mut trunc_got);
                premultiply_rgba8_trunc_scalar(&mut trunc_ref);
                assert_eq!(trunc_got, trunc_ref, "trunc mismatch at pixels={pixels} extra={extra}");
                assert_eq!(&trunc_got[pixels * 4..], tail_before.as_slice());

                let mut round_got = base.clone();
                let mut round_ref = base.clone();
                premultiply_rgba8_round(&mut round_got);
                premultiply_rgba8_round_scalar(&mut round_ref);
                assert_eq!(round_got, round_ref, "round mismatch at pixels={pixels} extra={extra}");
                assert_eq!(&round_got[pixels * 4..], tail_before.as_slice());
            }
        }
    }

    fn reference_blur_3pass_exact_div(alpha: &mut [u8], width: usize, height: usize, radius: usize) {
        if width == 0 || height == 0 || radius == 0 {
            return;
        }
        let win = (radius * 2 + 1) as u32;
        let half = radius as u32;
        let mut scratch = vec![0u8; width * height];
        for _ in 0..3 {
            for y in 0..height {
                for x in 0..width {
                    let mut sum = 0u32;
                    let x0 = x.saturating_sub(radius);
                    let x1 = (x + radius).min(width - 1);
                    for k in x0..=x1 {
                        sum += u32::from(alpha[y * width + k]);
                    }
                    scratch[y * width + x] = ((sum + half) / win) as u8;
                }
            }
            for y in 0..height {
                for x in 0..width {
                    let mut sum = 0u32;
                    let y0 = y.saturating_sub(radius);
                    let y1 = (y + radius).min(height - 1);
                    for k in y0..=y1 {
                        sum += u32::from(scratch[k * width + x]);
                    }
                    alpha[y * width + x] = ((sum + half) / win) as u8;
                }
            }
        }
    }

    #[test]
    fn box_blur_3pass_matches_exact_scalar_division_across_edge_dimensions_and_radii() {
        let dims = [0usize, 1, 2, 3, 7, 15, 16, 17, 31, 32, 33];
        let radii = [0usize, 1, 2, 3, 12, 24, 64, 128];

        for &w in &dims {
            for &h in &dims {
                let base: Vec<u8> = (0..w * h)
                    .map(|i| {
                        if i % 5 == 0 {
                            255
                        } else if i % 7 == 0 {
                            0
                        } else {
                            ((i * 53 + 11) & 0xff) as u8
                        }
                    })
                    .collect();

                for &r in &radii {
                    // Skip giant cross-product combinations only for huge loops; 11*11*8 is tiny (~968).
                    let mut got = base.clone();
                    let mut expected = base.clone();
                    box_blur_alpha_3pass(&mut got, w, h, r);
                    reference_blur_3pass_exact_div(&mut expected, w, h, r);
                    assert_eq!(
                        got, expected,
                        "box blur mismatch for w={w}, h={h}, radius={r}"
                    );
                }
            }
        }
    }

    #[test]
    fn fixed_point_reciprocal_is_exact_for_all_shadow_radii_1_to_128() {
        for r in 1usize..=128 {
            let win = (r * 2 + 1) as u32;
            let half = r as u32;
            let m31 = fixed_point_m31(win as usize).expect("m31 for r <= 128");
            for sum in 0..=(255 * win) {
                let exact = ((sum + half) / win) as u8;
                let fast = divide_window_u32(sum, half, win, Some(m31));
                assert_eq!(fast, exact, "reciprocal mismatch at r={r}, sum={sum}");
            }
        }
    }

    #[test]
    fn tint_shadow_matches_scalar_and_preserves_premultiplied_invariant() {
        let colors = [
            [0, 0, 0, 255],
            [15, 23, 42, 71],
            [255, 128, 64, 180],
            [255, 255, 255, 255],
        ];
        for &w in &[1usize, 2, 7, 15, 16, 17, 33] {
            for &h in &[1usize, 3, 16] {
                let pad_x = 3;
                let pad_y = 2;
                let mask_w = w + pad_x * 2;
                let mask_h = h + pad_y * 2;
                let blurred: Vec<u8> = (0..mask_w * mask_h)
                    .map(|i| ((i * 29 + 7) & 0xff) as u8)
                    .collect();
                let cutout: Vec<u8> = (0..w * h)
                    .map(|i| if i % 4 == 0 { 0 } else { ((i * 41 + 13) & 0xff) as u8 })
                    .collect();
                for color in colors {
                    let mut got = vec![0u8; w * h * 4];
                    let mut expected = vec![0u8; w * h * 4];
                    tint_shadow_alpha_to_premul_rgba(
                        &blurred, mask_w, pad_x, pad_y, &cutout, w, h, color, &mut got,
                    );
                    tint_shadow_alpha_to_premul_rgba_scalar(
                        &blurred, mask_w, pad_x, pad_y, &cutout, w, h, color, &mut expected,
                    );
                    assert_eq!(got, expected, "tint mismatch w={w} h={h} color={color:?}");
                    for px in got.chunks_exact(4) {
                        assert!(
                            px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3],
                            "premultiplied invariant violated: {px:?}"
                        );
                    }
                }
            }
        }
    }
}
