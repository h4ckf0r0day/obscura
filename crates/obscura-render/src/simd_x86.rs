//! x86_64 SIMD-accelerated pixel kernels for `obscura-render` (baseline SSE2 +
//! runtime-dispatched AVX2, bit-exact against the portable scalar reference).
//!
//! Strictly gated behind `#[cfg(all(feature = "paint", target_arch = "x86_64"))]`
//! so layout-only and non-x86_64 builds compile zero x86_64 SIMD code.
//!
//! Safety invariants:
//! - Baseline SSE2 functions use strictly SSE2 instructions (no SSSE3/SSE4.1)
//!   and unaligned memory operations (`_mm_loadu_si128`, `_mm_loadl_epi64`,
//!   `_mm_storeu_si128`).
//! - All 256-bit AVX2 functions carry `#[target_feature(enable = "avx2")]` and
//!   are entered exclusively after `std::is_x86_feature_detected!("avx2")`.

use std::arch::x86_64::*;

use crate::simd_neon::{
    box_blur_v_columns_scalar, premultiply_rgba8_round_scalar, premultiply_rgba8_trunc_scalar,
    tint_shadow_row_scalar,
};

/// Premultiply straight RGBA8 pixels in-place using truncating division
/// `(c * a) / 255` via runtime-dispatched AVX2 or baseline SSE2.
pub(crate) fn premultiply_rgba8_trunc(rgba: &mut [u8]) {
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability was verified at runtime above.
        unsafe { premultiply_rgba8_trunc_avx2(rgba) };
    } else {
        // SAFETY: SSE2 is guaranteed on all x86_64 targets.
        unsafe { premultiply_rgba8_trunc_sse2(rgba) };
    }
}

/// Premultiply straight RGBA8 pixels in-place using rounded division
/// `(c * a + 127) / 255` via runtime-dispatched AVX2 or baseline SSE2.
pub(crate) fn premultiply_rgba8_round(rgba: &mut [u8]) {
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability was verified at runtime above.
        unsafe { premultiply_rgba8_round_avx2(rgba) };
    } else {
        // SAFETY: SSE2 is guaranteed on all x86_64 targets.
        unsafe { premultiply_rgba8_round_sse2(rgba) };
    }
}

/// # Safety
/// Must only be called on `x86_64` (SSE2 is baseline). All pointer arithmetic
/// stays strictly within `rgba.len()`.
unsafe fn premultiply_rgba8_sse2_with_bias<const BIAS: i16>(rgba: &mut [u8]) {
    let zero = _mm_setzero_si128();
    let v_bias = _mm_set1_epi16(BIAS);
    let alpha_mask = _mm_setr_epi16(0, 0, 0, -1, 0, 0, 0, -1);

    let pixel_count = rgba.len() / 4;
    let mut p = 0usize;

    while p + 4 <= pixel_count {
        // SAFETY: `p + 4 <= rgba.len() / 4`, so `p * 4 + 16 <= rgba.len()`.
        let ptr = unsafe { rgba.as_mut_ptr().add(p * 4) };
        let v = unsafe { _mm_loadu_si128(ptr.cast::<__m128i>()) };

        let lo = _mm_unpacklo_epi8(v, zero);
        let hi = _mm_unpackhi_epi8(v, zero);

        let a_lo = _mm_shufflehi_epi16::<0xFF>(_mm_shufflelo_epi16::<0xFF>(lo));
        let a_hi = _mm_shufflehi_epi16::<0xFF>(_mm_shufflelo_epi16::<0xFF>(hi));

        let t_lo = _mm_add_epi16(_mm_mullo_epi16(lo, a_lo), v_bias);
        let t_hi = _mm_add_epi16(_mm_mullo_epi16(hi, a_hi), v_bias);

        let out_lo = _mm_srli_epi16(_mm_add_epi16(t_lo, _mm_srli_epi16(t_lo, 8)), 8);
        let out_hi = _mm_srli_epi16(_mm_add_epi16(t_hi, _mm_srli_epi16(t_hi, 8)), 8);

        let res_lo = _mm_or_si128(
            _mm_andnot_si128(alpha_mask, out_lo),
            _mm_and_si128(alpha_mask, lo),
        );
        let res_hi = _mm_or_si128(
            _mm_andnot_si128(alpha_mask, out_hi),
            _mm_and_si128(alpha_mask, hi),
        );

        let packed = _mm_packus_epi16(res_lo, res_hi);
        // SAFETY: `ptr` points to 16 valid writable bytes within `rgba`.
        unsafe { _mm_storeu_si128(ptr.cast::<__m128i>(), packed) };
        p += 4;
    }

    if BIAS == 1 {
        premultiply_rgba8_trunc_scalar(&mut rgba[p * 4..]);
    } else {
        premultiply_rgba8_round_scalar(&mut rgba[p * 4..]);
    }
}

/// # Safety
/// Must only be called on `x86_64` (SSE2 is baseline).
unsafe fn premultiply_rgba8_trunc_sse2(rgba: &mut [u8]) {
    // SAFETY: Caller guarantees x86_64 SSE2.
    unsafe { premultiply_rgba8_sse2_with_bias::<1>(rgba) };
}

/// # Safety
/// Must only be called on `x86_64` (SSE2 is baseline).
unsafe fn premultiply_rgba8_round_sse2(rgba: &mut [u8]) {
    // SAFETY: Caller guarantees x86_64 SSE2.
    unsafe { premultiply_rgba8_sse2_with_bias::<128>(rgba) };
}

/// # Safety
/// Must only be called when runtime detection confirmed `avx2` support.
/// All pointer arithmetic stays strictly within `rgba.len()`.
#[target_feature(enable = "avx2")]
unsafe fn premultiply_rgba8_avx2_with_bias<const BIAS: i16>(rgba: &mut [u8]) {
    let v_bias = _mm256_set1_epi16(BIAS);
    let pixel_count = rgba.len() / 4;
    let mut p = 0usize;

    while p + 8 <= pixel_count {
        // SAFETY: `p + 8 <= rgba.len() / 4`, so `p * 4 + 32 <= rgba.len()`.
        let ptr = unsafe { rgba.as_mut_ptr().add(p * 4) };
        let v03 = unsafe { _mm_loadu_si128(ptr.cast::<__m128i>()) };
        let v47 = unsafe { _mm_loadu_si128(ptr.add(16).cast::<__m128i>()) };

        let p03 = _mm256_cvtepu8_epi16(v03);
        let p47 = _mm256_cvtepu8_epi16(v47);

        let a03 = _mm256_shufflehi_epi16::<0xFF>(_mm256_shufflelo_epi16::<0xFF>(p03));
        let a47 = _mm256_shufflehi_epi16::<0xFF>(_mm256_shufflelo_epi16::<0xFF>(p47));

        let t03 = _mm256_add_epi16(_mm256_mullo_epi16(p03, a03), v_bias);
        let t47 = _mm256_add_epi16(_mm256_mullo_epi16(p47, a47), v_bias);

        let out03 = _mm256_srli_epi16(_mm256_add_epi16(t03, _mm256_srli_epi16(t03, 8)), 8);
        let out47 = _mm256_srli_epi16(_mm256_add_epi16(t47, _mm256_srli_epi16(t47, 8)), 8);

        let res03 = _mm256_blend_epi16::<0x88>(out03, p03);
        let res47 = _mm256_blend_epi16::<0x88>(out47, p47);

        let packed = _mm256_permute4x64_epi64::<0xD8>(_mm256_packus_epi16(res03, res47));
        // SAFETY: `ptr` points to 32 valid writable bytes within `rgba`.
        unsafe { _mm256_storeu_si256(ptr.cast::<__m256i>(), packed) };
        p += 8;
    }

    // Handle 4..7 pixel tail via baseline SSE2 and remaining 0..3 pixels via scalar.
    // SAFETY: SSE2 is guaranteed on all x86_64 targets.
    unsafe { premultiply_rgba8_sse2_with_bias::<BIAS>(&mut rgba[p * 4..]) };
}

/// # Safety
/// Must only be called when runtime detection confirmed `avx2` support.
#[target_feature(enable = "avx2")]
unsafe fn premultiply_rgba8_trunc_avx2(rgba: &mut [u8]) {
    // SAFETY: Caller verified AVX2 availability.
    unsafe { premultiply_rgba8_avx2_with_bias::<1>(rgba) };
}

/// # Safety
/// Must only be called when runtime detection confirmed `avx2` support.
#[target_feature(enable = "avx2")]
unsafe fn premultiply_rgba8_round_avx2(rgba: &mut [u8]) {
    // SAFETY: Caller verified AVX2 availability.
    unsafe { premultiply_rgba8_avx2_with_bias::<128>(rgba) };
}

/// Vertical single-pass sliding-window box blur with exact 31-bit fixed-point
/// unsigned reciprocal (`((sum + radius) * m31) >> 31`), dispatching AVX2 at
/// runtime with baseline SSE2 fallback.
pub(crate) fn box_blur_v_pass(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
    m31: u32,
) {
    if width == 0 || height == 0 || radius == 0 {
        return;
    }
    let Some(expected) = width.checked_mul(height) else {
        return;
    };
    if src.len() < expected || dst.len() < expected {
        return;
    }
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability and slice lengths verified above.
        unsafe { box_blur_v_pass_avx2(src, dst, width, height, radius, m31) };
    } else {
        // SAFETY: SSE2 is baseline on x86_64 and slice lengths verified above.
        unsafe { box_blur_v_pass_sse2(src, dst, width, height, radius, m31) };
    }
}

#[inline]
unsafe fn mul_m31_u32x4_sse2(sum: __m128i, v_half: __m128i, v_m31: __m128i) -> __m128i {
    let n = _mm_add_epi32(sum, v_half);
    let ev = _mm_srli_epi64::<31>(_mm_mul_epu32(n, v_m31));
    let n_odd = _mm_srli_epi64::<32>(n);
    let od = _mm_slli_epi64::<32>(_mm_srli_epi64::<31>(_mm_mul_epu32(n_odd, v_m31)));
    _mm_or_si128(ev, od)
}

/// # Safety
/// Must only be called on `x86_64` with `src.len() >= width * height`,
/// `dst.len() >= width * height`, `width > 0`, `height > 0`, and `m31`
/// computed by `fixed_point_m31(radius * 2 + 1)`.
unsafe fn box_blur_v_strip16_sse2(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
    m31: u32,
    x_start: usize,
) {
    let zero = _mm_setzero_si128();
    let v_half = _mm_set1_epi32(radius as i32);
    let v_m31 = _mm_set1_epi32(m31 as i32);
    let init_end = radius.min(height - 1);
    let src_ptr = src.as_ptr();
    let dst_ptr = dst.as_mut_ptr();

    let mut x = x_start;
    while x + 16 <= width {
        let mut s0 = _mm_setzero_si128();
        let mut s1 = _mm_setzero_si128();
        let mut s2 = _mm_setzero_si128();
        let mut s3 = _mm_setzero_si128();

        for y in 0..=init_end {
            // SAFETY: `y < height` and `x + 16 <= width`, so `y * width + x + 16 <= src.len()`.
            let v = unsafe { _mm_loadu_si128(src_ptr.add(y * width + x).cast::<__m128i>()) };
            let lo16 = _mm_unpacklo_epi8(v, zero);
            let hi16 = _mm_unpackhi_epi8(v, zero);
            s0 = _mm_add_epi32(s0, _mm_unpacklo_epi16(lo16, zero));
            s1 = _mm_add_epi32(s1, _mm_unpackhi_epi16(lo16, zero));
            s2 = _mm_add_epi32(s2, _mm_unpacklo_epi16(hi16, zero));
            s3 = _mm_add_epi32(s3, _mm_unpackhi_epi16(hi16, zero));
        }

        for y in 0..height {
            // SAFETY: SSE2 is guaranteed on x86_64.
            let q0 = unsafe { mul_m31_u32x4_sse2(s0, v_half, v_m31) };
            let q1 = unsafe { mul_m31_u32x4_sse2(s1, v_half, v_m31) };
            let q2 = unsafe { mul_m31_u32x4_sse2(s2, v_half, v_m31) };
            let q3 = unsafe { mul_m31_u32x4_sse2(s3, v_half, v_m31) };

            let u16_lo = _mm_packs_epi32(q0, q1);
            let u16_hi = _mm_packs_epi32(q2, q3);
            let out = _mm_packus_epi16(u16_lo, u16_hi);
            // SAFETY: `y < height` and `x + 16 <= width`, so `y * width + x + 16 <= dst.len()`.
            unsafe { _mm_storeu_si128(dst_ptr.add(y * width + x).cast::<__m128i>(), out) };

            let add_y = y + radius + 1;
            if add_y < height {
                // SAFETY: `add_y < height` and `x + 16 <= width`.
                let v =
                    unsafe { _mm_loadu_si128(src_ptr.add(add_y * width + x).cast::<__m128i>()) };
                let lo16 = _mm_unpacklo_epi8(v, zero);
                let hi16 = _mm_unpackhi_epi8(v, zero);
                s0 = _mm_add_epi32(s0, _mm_unpacklo_epi16(lo16, zero));
                s1 = _mm_add_epi32(s1, _mm_unpackhi_epi16(lo16, zero));
                s2 = _mm_add_epi32(s2, _mm_unpacklo_epi16(hi16, zero));
                s3 = _mm_add_epi32(s3, _mm_unpackhi_epi16(hi16, zero));
            }
            if y >= radius {
                let sub_y = y - radius;
                // SAFETY: `sub_y < height` and `x + 16 <= width`.
                let v =
                    unsafe { _mm_loadu_si128(src_ptr.add(sub_y * width + x).cast::<__m128i>()) };
                let lo16 = _mm_unpacklo_epi8(v, zero);
                let hi16 = _mm_unpackhi_epi8(v, zero);
                s0 = _mm_sub_epi32(s0, _mm_unpacklo_epi16(lo16, zero));
                s1 = _mm_sub_epi32(s1, _mm_unpackhi_epi16(lo16, zero));
                s2 = _mm_sub_epi32(s2, _mm_unpacklo_epi16(hi16, zero));
                s3 = _mm_sub_epi32(s3, _mm_unpackhi_epi16(hi16, zero));
            }
        }
        x += 16;
    }

    if x < width {
        box_blur_v_columns_scalar(src, dst, width, height, radius, x, width);
    }
}

/// # Safety
/// Must only be called on `x86_64` with valid slice lengths (`>= width * height`).
unsafe fn box_blur_v_pass_sse2(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
    m31: u32,
) {
    if width == 0 || height == 0 || radius == 0 {
        return;
    }
    // SAFETY: Caller validated bounds and x86_64 SSE2.
    unsafe { box_blur_v_strip16_sse2(src, dst, width, height, radius, m31, 0) };
}

#[target_feature(enable = "avx2")]
unsafe fn mul_m31_u32x8_avx2(sum: __m256i, v_half: __m256i, v_m31: __m256i) -> __m256i {
    let n = _mm256_add_epi32(sum, v_half);
    let ev = _mm256_srli_epi64::<31>(_mm256_mul_epu32(n, v_m31));
    let n_odd = _mm256_srli_epi64::<32>(n);
    let od = _mm256_slli_epi64::<32>(_mm256_srli_epi64::<31>(_mm256_mul_epu32(n_odd, v_m31)));
    _mm256_or_si256(ev, od)
}

/// # Safety
/// Must only be called when runtime detection confirmed `avx2` support, with
/// `src.len() >= width * height`, `dst.len() >= width * height`, and `m31`
/// computed by `fixed_point_m31(radius * 2 + 1)`.
#[target_feature(enable = "avx2")]
unsafe fn box_blur_v_pass_avx2(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
    m31: u32,
) {
    if width == 0 || height == 0 || radius == 0 {
        return;
    }
    let v_half = _mm256_set1_epi32(radius as i32);
    let v_m31 = _mm256_set1_epi32(m31 as i32);
    let init_end = radius.min(height - 1);
    let src_ptr = src.as_ptr();
    let dst_ptr = dst.as_mut_ptr();

    let mut x = 0usize;
    while x + 32 <= width {
        let mut s0 = _mm256_setzero_si256();
        let mut s1 = _mm256_setzero_si256();
        let mut s2 = _mm256_setzero_si256();
        let mut s3 = _mm256_setzero_si256();

        for y in 0..=init_end {
            // SAFETY: `y < height` and `x + 32 <= width`, so `y * width + x + 32 <= src.len()`.
            let row_ptr = unsafe { src_ptr.add(y * width + x) };
            let c0 = _mm256_cvtepu8_epi32(unsafe { _mm_loadl_epi64(row_ptr.cast::<__m128i>()) });
            let c1 = _mm256_cvtepu8_epi32(unsafe {
                _mm_loadl_epi64(row_ptr.add(8).cast::<__m128i>())
            });
            let c2 = _mm256_cvtepu8_epi32(unsafe {
                _mm_loadl_epi64(row_ptr.add(16).cast::<__m128i>())
            });
            let c3 = _mm256_cvtepu8_epi32(unsafe {
                _mm_loadl_epi64(row_ptr.add(24).cast::<__m128i>())
            });
            s0 = _mm256_add_epi32(s0, c0);
            s1 = _mm256_add_epi32(s1, c1);
            s2 = _mm256_add_epi32(s2, c2);
            s3 = _mm256_add_epi32(s3, c3);
        }

        for y in 0..height {
            // SAFETY: Caller verified AVX2 support.
            let q0 = unsafe { mul_m31_u32x8_avx2(s0, v_half, v_m31) };
            let q1 = unsafe { mul_m31_u32x8_avx2(s1, v_half, v_m31) };
            let q2 = unsafe { mul_m31_u32x8_avx2(s2, v_half, v_m31) };
            let q3 = unsafe { mul_m31_u32x8_avx2(s3, v_half, v_m31) };

            let p01 = _mm256_permute4x64_epi64::<0xD8>(_mm256_packs_epi32(q0, q1));
            let p23 = _mm256_permute4x64_epi64::<0xD8>(_mm256_packs_epi32(q2, q3));
            let out = _mm256_permute4x64_epi64::<0xD8>(_mm256_packus_epi16(p01, p23));
            // SAFETY: `y < height` and `x + 32 <= width`, so `y * width + x + 32 <= dst.len()`.
            unsafe { _mm256_storeu_si256(dst_ptr.add(y * width + x).cast::<__m256i>(), out) };

            let add_y = y + radius + 1;
            if add_y < height {
                // SAFETY: `add_y < height` and `x + 32 <= width`.
                let row_ptr = unsafe { src_ptr.add(add_y * width + x) };
                let c0 =
                    _mm256_cvtepu8_epi32(unsafe { _mm_loadl_epi64(row_ptr.cast::<__m128i>()) });
                let c1 = _mm256_cvtepu8_epi32(unsafe {
                    _mm_loadl_epi64(row_ptr.add(8).cast::<__m128i>())
                });
                let c2 = _mm256_cvtepu8_epi32(unsafe {
                    _mm_loadl_epi64(row_ptr.add(16).cast::<__m128i>())
                });
                let c3 = _mm256_cvtepu8_epi32(unsafe {
                    _mm_loadl_epi64(row_ptr.add(24).cast::<__m128i>())
                });
                s0 = _mm256_add_epi32(s0, c0);
                s1 = _mm256_add_epi32(s1, c1);
                s2 = _mm256_add_epi32(s2, c2);
                s3 = _mm256_add_epi32(s3, c3);
            }
            if y >= radius {
                let sub_y = y - radius;
                // SAFETY: `sub_y < height` and `x + 32 <= width`.
                let row_ptr = unsafe { src_ptr.add(sub_y * width + x) };
                let c0 =
                    _mm256_cvtepu8_epi32(unsafe { _mm_loadl_epi64(row_ptr.cast::<__m128i>()) });
                let c1 = _mm256_cvtepu8_epi32(unsafe {
                    _mm_loadl_epi64(row_ptr.add(8).cast::<__m128i>())
                });
                let c2 = _mm256_cvtepu8_epi32(unsafe {
                    _mm_loadl_epi64(row_ptr.add(16).cast::<__m128i>())
                });
                let c3 = _mm256_cvtepu8_epi32(unsafe {
                    _mm_loadl_epi64(row_ptr.add(24).cast::<__m128i>())
                });
                s0 = _mm256_sub_epi32(s0, c0);
                s1 = _mm256_sub_epi32(s1, c1);
                s2 = _mm256_sub_epi32(s2, c2);
                s3 = _mm256_sub_epi32(s3, c3);
            }
        }
        x += 32;
    }

    if x < width {
        // SAFETY: SSE2 is guaranteed on x86_64; handles 16-col strip + scalar tail.
        unsafe { box_blur_v_strip16_sse2(src, dst, width, height, radius, m31, x) };
    }
}

/// Tint a cropped window `(pad_x, pad_y, out_w, out_h)` of a blurred `u8` alpha
/// mask with straight `color` and an element cutout `cutout_mask`, writing
/// premultiplied RGBA8 pixels into `out_rgba` via runtime-dispatched AVX2 or
/// baseline SSE2.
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
    if !tint_bounds_valid(
        blurred_mask.len(),
        mask_w,
        pad_x,
        pad_y,
        cutout_mask.len(),
        out_w,
        out_h,
        out_rgba.len(),
    ) {
        return;
    }
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability and slice bounds validated above.
        unsafe {
            tint_shadow_alpha_to_premul_rgba_avx2(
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
    } else {
        // SAFETY: SSE2 is baseline on x86_64 and slice bounds validated above.
        unsafe {
            tint_shadow_alpha_to_premul_rgba_sse2(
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
}

#[allow(clippy::too_many_arguments)]
fn tint_bounds_valid(
    blurred_len: usize,
    mask_w: usize,
    pad_x: usize,
    pad_y: usize,
    cutout_len: usize,
    out_w: usize,
    out_h: usize,
    out_rgba_len: usize,
) -> bool {
    if out_w == 0 || out_h == 0 {
        return false;
    }
    let Some(out_pixels) = out_w.checked_mul(out_h) else {
        return false;
    };
    let Some(out_bytes) = out_pixels.checked_mul(4) else {
        return false;
    };
    let Some(max_mask_end) = pad_y
        .checked_add(out_h)
        .and_then(|end_y| end_y.checked_sub(1))
        .and_then(|last_y| last_y.checked_mul(mask_w))
        .and_then(|row_off| row_off.checked_add(pad_x))
        .and_then(|col_off| col_off.checked_add(out_w))
    else {
        return false;
    };
    blurred_len >= max_mask_end && cutout_len >= out_pixels && out_rgba_len >= out_bytes
}

#[inline]
unsafe fn div255_round_u16x8_sse2(prod: __m128i, bias: __m128i) -> __m128i {
    let t = _mm_add_epi16(prod, bias);
    _mm_srli_epi16(_mm_add_epi16(t, _mm_srli_epi16(t, 8)), 8)
}

/// # Safety
/// Must only be called on `x86_64` with bounds validated by `tint_bounds_valid`.
unsafe fn tint_shadow_row_sse2(
    blur_row: &[u8],
    cut_row: &[u8],
    out_row: &mut [u8],
    color: [u8; 4],
) {
    let out_w = blur_row.len();
    let zero = _mm_setzero_si128();
    let bias = _mm_set1_epi16(128);
    let v_cr = _mm_set1_epi16(i16::from(color[0]));
    let v_cg = _mm_set1_epi16(i16::from(color[1]));
    let v_cb = _mm_set1_epi16(i16::from(color[2]));
    let v_ca = _mm_set1_epi16(i16::from(color[3]));

    let mut x = 0usize;
    while x + 8 <= out_w {
        // SAFETY: `x + 8 <= out_w == blur_row.len() == cut_row.len()`.
        let b8 = unsafe { _mm_loadl_epi64(blur_row.as_ptr().add(x).cast::<__m128i>()) };
        let m8 = unsafe { _mm_loadl_epi64(cut_row.as_ptr().add(x).cast::<__m128i>()) };
        let b16 = _mm_unpacklo_epi8(b8, zero);
        let m16 = _mm_unpacklo_epi8(m8, zero);

        // SAFETY: SSE2 is guaranteed on x86_64.
        let cov = unsafe { div255_round_u16x8_sse2(_mm_mullo_epi16(b16, m16), bias) };
        let a16 = unsafe { div255_round_u16x8_sse2(_mm_mullo_epi16(cov, v_ca), bias) };
        let r16 = unsafe { div255_round_u16x8_sse2(_mm_mullo_epi16(v_cr, a16), bias) };
        let g16 = unsafe { div255_round_u16x8_sse2(_mm_mullo_epi16(v_cg, a16), bias) };
        let bl16 = unsafe { div255_round_u16x8_sse2(_mm_mullo_epi16(v_cb, a16), bias) };

        let r8 = _mm_packus_epi16(r16, zero);
        let g8 = _mm_packus_epi16(g16, zero);
        let b8 = _mm_packus_epi16(bl16, zero);
        let a8 = _mm_packus_epi16(a16, zero);

        let rg = _mm_unpacklo_epi8(r8, g8);
        let ba = _mm_unpacklo_epi8(b8, a8);
        let rgba_03 = _mm_unpacklo_epi16(rg, ba);
        let rgba_47 = _mm_unpackhi_epi16(rg, ba);

        // SAFETY: `(x + 8) * 4 <= out_w * 4 == out_row.len()`.
        let out_ptr = unsafe { out_row.as_mut_ptr().add(x * 4) };
        unsafe { _mm_storeu_si128(out_ptr.cast::<__m128i>(), rgba_03) };
        unsafe { _mm_storeu_si128(out_ptr.add(16).cast::<__m128i>(), rgba_47) };
        x += 8;
    }

    if x < out_w {
        tint_shadow_row_scalar(&blur_row[x..], &cut_row[x..], &mut out_row[x * 4..], color);
    }
}

/// # Safety
/// Must only be called on `x86_64` with bounds validated by `tint_bounds_valid`.
#[allow(clippy::too_many_arguments)]
unsafe fn tint_shadow_alpha_to_premul_rgba_sse2(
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
        // SAFETY: Caller validated bounds and x86_64 SSE2.
        unsafe {
            tint_shadow_row_sse2(
                &blurred_mask[blur_start..blur_start + out_w],
                &cutout_mask[cut_start..cut_start + out_w],
                &mut out_rgba[out_start..out_start + out_w * 4],
                color,
            );
        }
    }
}

#[target_feature(enable = "avx2")]
unsafe fn div255_round_u16x16_avx2(prod: __m256i, bias: __m256i) -> __m256i {
    let t = _mm256_add_epi16(prod, bias);
    _mm256_srli_epi16(_mm256_add_epi16(t, _mm256_srli_epi16(t, 8)), 8)
}

/// # Safety
/// Must only be called when runtime detection confirmed `avx2` support, with
/// bounds validated by `tint_bounds_valid`.
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn tint_shadow_alpha_to_premul_rgba_avx2(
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
    let zero = _mm256_setzero_si256();
    let bias = _mm256_set1_epi16(128);
    let v_cr = _mm256_set1_epi16(i16::from(color[0]));
    let v_cg = _mm256_set1_epi16(i16::from(color[1]));
    let v_cb = _mm256_set1_epi16(i16::from(color[2]));
    let v_ca = _mm256_set1_epi16(i16::from(color[3]));

    for y in 0..out_h {
        let blur_start = (pad_y + y) * mask_w + pad_x;
        let cut_start = y * out_w;
        let out_start = cut_start * 4;
        let blur_row = &blurred_mask[blur_start..blur_start + out_w];
        let cut_row = &cutout_mask[cut_start..cut_start + out_w];
        let out_row = &mut out_rgba[out_start..out_start + out_w * 4];

        let mut x = 0usize;
        while x + 16 <= out_w {
            // SAFETY: `x + 16 <= out_w`, so 16-byte loads stay strictly in bounds.
            let b16 = _mm256_cvtepu8_epi16(unsafe {
                _mm_loadu_si128(blur_row.as_ptr().add(x).cast::<__m128i>())
            });
            let m16 = _mm256_cvtepu8_epi16(unsafe {
                _mm_loadu_si128(cut_row.as_ptr().add(x).cast::<__m128i>())
            });

            // SAFETY: Caller verified AVX2 support.
            let cov = unsafe { div255_round_u16x16_avx2(_mm256_mullo_epi16(b16, m16), bias) };
            let a16 = unsafe { div255_round_u16x16_avx2(_mm256_mullo_epi16(cov, v_ca), bias) };
            let r16 = unsafe { div255_round_u16x16_avx2(_mm256_mullo_epi16(v_cr, a16), bias) };
            let g16 = unsafe { div255_round_u16x16_avx2(_mm256_mullo_epi16(v_cg, a16), bias) };
            let bl16 = unsafe { div255_round_u16x16_avx2(_mm256_mullo_epi16(v_cb, a16), bias) };

            let r_lane = _mm256_packus_epi16(r16, zero);
            let g_lane = _mm256_packus_epi16(g16, zero);
            let b_lane = _mm256_packus_epi16(bl16, zero);
            let a_lane = _mm256_packus_epi16(a16, zero);

            let rg = _mm256_unpacklo_epi8(r_lane, g_lane);
            let ba = _mm256_unpacklo_epi8(b_lane, a_lane);
            let p_03_8b = _mm256_unpacklo_epi16(rg, ba);
            let p_47_cf = _mm256_unpackhi_epi16(rg, ba);

            let out_07 = _mm256_permute2x128_si256::<0x20>(p_03_8b, p_47_cf);
            let out_8f = _mm256_permute2x128_si256::<0x31>(p_03_8b, p_47_cf);

            // SAFETY: `(x + 16) * 4 <= out_w * 4 == out_row.len()`.
            let out_ptr = unsafe { out_row.as_mut_ptr().add(x * 4) };
            unsafe { _mm256_storeu_si256(out_ptr.cast::<__m256i>(), out_07) };
            unsafe { _mm256_storeu_si256(out_ptr.add(32).cast::<__m256i>(), out_8f) };
            x += 16;
        }

        if x < out_w {
            // SAFETY: SSE2 is guaranteed on x86_64; handles 8-px strip + scalar tail.
            unsafe {
                tint_shadow_row_sse2(
                    &blur_row[x..],
                    &cut_row[x..],
                    &mut out_row[x * 4..],
                    color,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd_neon::{
        box_blur_alpha_3pass, fixed_point_m31, tint_shadow_alpha_to_premul_rgba_scalar,
    };

    fn require_avx2_if_requested() -> bool {
        let has_avx2 = std::is_x86_feature_detected!("avx2");
        if std::env::var("OBSCURA_REQUIRE_AVX2").ok().as_deref() == Some("1") {
            assert!(
                has_avx2,
                "OBSCURA_REQUIRE_AVX2=1 set but CPU does not report AVX2"
            );
        }
        has_avx2
    }

    #[test]
    fn x86_premultiply_trunc_and_round_are_bit_exact_across_all_65536_pairs() {
        let has_avx2 = require_avx2_if_requested();

        let mut base = Vec::with_capacity(256 * 256 * 4);
        let mut expected_trunc = Vec::with_capacity(256 * 256 * 4);
        let mut expected_round = Vec::with_capacity(256 * 256 * 4);
        for c in 0u16..=255 {
            for a in 0u16..=255 {
                let c8 = c as u8;
                let a8 = a as u8;
                let g8 = c8.wrapping_mul(3).wrapping_add(17);
                let b8 = c8.wrapping_mul(7).wrapping_add(53);
                base.extend_from_slice(&[c8, g8, b8, a8]);
                expected_trunc.extend_from_slice(&[
                    ((u32::from(c8) * u32::from(a8)) / 255) as u8,
                    ((u32::from(g8) * u32::from(a8)) / 255) as u8,
                    ((u32::from(b8) * u32::from(a8)) / 255) as u8,
                    a8,
                ]);
                expected_round.extend_from_slice(&[
                    ((u32::from(c8) * u32::from(a8) + 127) / 255) as u8,
                    ((u32::from(g8) * u32::from(a8) + 127) / 255) as u8,
                    ((u32::from(b8) * u32::from(a8) + 127) / 255) as u8,
                    a8,
                ]);
            }
        }

        let mut sse2_t = base.clone();
        unsafe { premultiply_rgba8_trunc_sse2(&mut sse2_t) };
        assert_eq!(sse2_t, expected_trunc, "SSE2 trunc mismatch");

        let mut sse2_r = base.clone();
        unsafe { premultiply_rgba8_round_sse2(&mut sse2_r) };
        assert_eq!(sse2_r, expected_round, "SSE2 round mismatch");

        let mut disp_t = base.clone();
        premultiply_rgba8_trunc(&mut disp_t);
        assert_eq!(disp_t, expected_trunc, "dispatch trunc mismatch");

        let mut disp_r = base.clone();
        premultiply_rgba8_round(&mut disp_r);
        assert_eq!(disp_r, expected_round, "dispatch round mismatch");

        if has_avx2 {
            let mut avx2_t = base.clone();
            unsafe { premultiply_rgba8_trunc_avx2(&mut avx2_t) };
            assert_eq!(avx2_t, expected_trunc, "AVX2 trunc mismatch");

            let mut avx2_r = base.clone();
            unsafe { premultiply_rgba8_round_avx2(&mut avx2_r) };
            assert_eq!(avx2_r, expected_round, "AVX2 round mismatch");
        }
    }

    #[test]
    fn x86_premultiply_handles_all_tail_lengths_and_preserves_trailing_bytes() {
        let has_avx2 = require_avx2_if_requested();

        for pixels in 0usize..=33 {
            for extra in 0usize..=3 {
                let len = pixels * 4 + extra;
                let base: Vec<u8> = (0..len).map(|i| ((i * 37 + 19) & 0xff) as u8).collect();
                let tail_before = base[pixels * 4..].to_vec();

                let mut ref_t = base.clone();
                premultiply_rgba8_trunc_scalar(&mut ref_t);
                let mut ref_r = base.clone();
                premultiply_rgba8_round_scalar(&mut ref_r);

                let mut sse2_t = base.clone();
                unsafe { premultiply_rgba8_trunc_sse2(&mut sse2_t) };
                assert_eq!(sse2_t, ref_t, "SSE2 trunc tail mismatch p={pixels} e={extra}");
                assert_eq!(&sse2_t[pixels * 4..], tail_before.as_slice());

                let mut sse2_r = base.clone();
                unsafe { premultiply_rgba8_round_sse2(&mut sse2_r) };
                assert_eq!(sse2_r, ref_r, "SSE2 round tail mismatch p={pixels} e={extra}");
                assert_eq!(&sse2_r[pixels * 4..], tail_before.as_slice());

                if has_avx2 {
                    let mut avx2_t = base.clone();
                    unsafe { premultiply_rgba8_trunc_avx2(&mut avx2_t) };
                    assert_eq!(avx2_t, ref_t, "AVX2 trunc tail mismatch p={pixels} e={extra}");
                    assert_eq!(&avx2_t[pixels * 4..], tail_before.as_slice());

                    let mut avx2_r = base.clone();
                    unsafe { premultiply_rgba8_round_avx2(&mut avx2_r) };
                    assert_eq!(avx2_r, ref_r, "AVX2 round tail mismatch p={pixels} e={extra}");
                    assert_eq!(&avx2_r[pixels * 4..], tail_before.as_slice());
                }
            }
        }
    }

    fn reference_blur_v_exact(src: &[u8], dst: &mut [u8], width: usize, height: usize, radius: usize) {
        if width == 0 || height == 0 || radius == 0 {
            return;
        }
        let win = (radius * 2 + 1) as u32;
        let half = radius as u32;
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0u32;
                let y0 = y.saturating_sub(radius);
                let y1 = (y + radius).min(height - 1);
                for k in y0..=y1 {
                    sum += u32::from(src[k * width + x]);
                }
                dst[y * width + x] = ((sum + half) / win) as u8;
            }
        }
    }

    fn reference_blur_3pass_exact(alpha: &mut [u8], width: usize, height: usize, radius: usize) {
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
            reference_blur_v_exact(&scratch, alpha, width, height, radius);
        }
    }

    #[test]
    fn x86_box_blur_sse2_avx2_and_3pass_match_exact_scalar_division() {
        let has_avx2 = require_avx2_if_requested();
        let dims = [0usize, 1, 2, 3, 7, 15, 16, 17, 31, 32, 33, 63, 64, 65];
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
                    if r > 0 && w > 0 && h > 0 {
                        let m31 = fixed_point_m31(r * 2 + 1).expect("m31 for r <= 128");
                        let mut expected_v = vec![0u8; w * h];
                        reference_blur_v_exact(&base, &mut expected_v, w, h, r);

                        let mut sse2_v = vec![0u8; w * h];
                        unsafe { box_blur_v_pass_sse2(&base, &mut sse2_v, w, h, r, m31) };
                        assert_eq!(sse2_v, expected_v, "SSE2 blur_v mismatch w={w} h={h} r={r}");

                        if has_avx2 {
                            let mut avx2_v = vec![0u8; w * h];
                            unsafe { box_blur_v_pass_avx2(&base, &mut avx2_v, w, h, r, m31) };
                            assert_eq!(avx2_v, expected_v, "AVX2 blur_v mismatch w={w} h={h} r={r}");
                        }
                    }

                    // Full 3-pass dispatch verification on representative sizes.
                    if w <= 33 && h <= 33 {
                        let mut got3 = base.clone();
                        let mut exp3 = base.clone();
                        box_blur_alpha_3pass(&mut got3, w, h, r);
                        reference_blur_3pass_exact(&mut exp3, w, h, r);
                        assert_eq!(got3, exp3, "3-pass blur mismatch w={w} h={h} r={r}");
                    }
                }
            }
        }
    }

    #[test]
    fn x86_tint_shadow_sse2_and_avx2_match_scalar_and_preserve_premultiplied_invariant() {
        let has_avx2 = require_avx2_if_requested();
        let colors = [
            [0, 0, 0, 255],
            [15, 23, 42, 71],
            [255, 128, 64, 180],
            [255, 255, 255, 255],
        ];
        for w in 0usize..=65 {
            for &h in &[1usize, 3] {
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
                    let mut expected = vec![0u8; w * h * 4];
                    if w > 0 {
                        tint_shadow_alpha_to_premul_rgba_scalar(
                            &blurred, mask_w, pad_x, pad_y, &cutout, w, h, color, &mut expected,
                        );
                    }

                    let mut sse2_out = vec![0u8; w * h * 4];
                    if w > 0 {
                        unsafe {
                            tint_shadow_alpha_to_premul_rgba_sse2(
                                &blurred, mask_w, pad_x, pad_y, &cutout, w, h, color, &mut sse2_out,
                            );
                        }
                    }
                    assert_eq!(sse2_out, expected, "SSE2 tint mismatch w={w} h={h} color={color:?}");

                    let mut disp_out = vec![0u8; w * h * 4];
                    tint_shadow_alpha_to_premul_rgba(
                        &blurred, mask_w, pad_x, pad_y, &cutout, w, h, color, &mut disp_out,
                    );
                    assert_eq!(disp_out, expected, "dispatch tint mismatch w={w} h={h} color={color:?}");

                    for px in disp_out.chunks_exact(4) {
                        assert!(
                            px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3],
                            "premultiplied invariant violated: {px:?}"
                        );
                    }

                    if has_avx2 && w > 0 {
                        let mut avx2_out = vec![0u8; w * h * 4];
                        unsafe {
                            tint_shadow_alpha_to_premul_rgba_avx2(
                                &blurred, mask_w, pad_x, pad_y, &cutout, w, h, color, &mut avx2_out,
                            );
                        }
                        assert_eq!(
                            avx2_out, expected,
                            "AVX2 tint mismatch w={w} h={h} color={color:?}"
                        );
                    }
                }
            }
        }
    }
}
