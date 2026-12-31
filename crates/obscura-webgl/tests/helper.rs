#![cfg(unix)]

use std::process::Command;

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn software_session_preserves_pixels_across_repeated_draw_buffer_reads() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(5);
    let mut session = obscura_webgl::Session::start_webgl(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        16,
        16,
        timeout,
    )
    .unwrap();
    // Require actual, changing nonempty replies throughout the same session.
    for frame in 0..512 {
        let color = if frame % 2 == 0 { [1., 0., 0., 1.] } else { [0., 1., 0., 1.] };
        let expected = if frame % 2 == 0 { [255, 0, 0, 255] } else { [0, 255, 0, 255] };
        let batch = Batch {
            width: 16,
            height: 16,
            commands: vec![
                Draw::Clear(color),
                Draw::ReadPixelsRect { x: 0, y: 0, width: 16, height: 16 },
                Draw::GetError,
            ],
        };
        let replies = session.execute(&batch, timeout).unwrap();
        assert_eq!(replies[0], expected.repeat(16 * 16), "frame {frame}");
        assert_eq!(replies[1], 0u32.to_le_bytes(), "frame {frame}");
    }
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn object_budget_exhaustion_preserves_session_and_recovers_after_delete() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start_webgl(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        1,
        1,
        timeout,
    )
    .unwrap();
    for first in [1, 65] {
        session
            .execute(
                &Batch {
                    width: 1,
                    height: 1,
                    commands: (first..first + 64).map(Draw::CreateTexture).collect(),
                },
                timeout,
            )
            .unwrap();
    }
    let result = session
        .execute_with_status(
            &Batch {
                width: 1,
                height: 1,
                commands: vec![
                    Draw::CreateTexture(129),
                    Draw::Clear([1., 0., 0., 1.]),
                    Draw::ReadPixels,
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(result.errors.len(), 1);
    assert_eq!(result.errors[0].command_index, 0);
    assert_eq!(result.errors[0].code, 0x0505);
    assert_eq!(result.replies, vec![vec![255, 0, 0, 255]]);
    session
        .execute(
            &Batch {
                width: 1,
                height: 1,
                commands: vec![Draw::DeleteTexture(1), Draw::CreateTexture(129)],
            },
            timeout,
        )
        .unwrap();
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn native_webgl_queries_report_actual_state_and_resize_preserves_objects() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start_webgl(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        2,
        2,
        timeout,
    )
    .unwrap();
    let replies = session.execute(&Batch {width:2,height:2,commands:vec![
        Draw::GetParameter(0x0d56), Draw::GetParameter(0x0d33),
        Draw::ShaderPrecision {shader:0x8b30,precision:0x8df2},
        Draw::CreateShader {id:1,kind:0x8b31},
        Draw::ShaderSource {id:1,source:"attribute vec4 pos; uniform float scale; void main(){ gl_Position=pos*scale; }".into()},
        Draw::CompileShader(1),
        Draw::CreateShader {id:2,kind:0x8b30},
        Draw::ShaderSource {id:2,source:"precision mediump float; void main(){ gl_FragColor=vec4(1.); }".into()},
        Draw::CompileShader(2), Draw::CreateProgram(1),
        Draw::AttachShader {program:1,shader:1}, Draw::AttachShader {program:1,shader:2},
        Draw::LinkProgram(1), Draw::ProgramParameter {id:1,pname:0x8b86},
        Draw::ActiveInfo {program:1,index:0,uniform:true},
        Draw::GetAttribLocation {program:1,name:"pos".into()},
        Draw::GetUniformLocation {program:1,name:"missing".into()},
        Draw::UseProgram(1), Draw::UniformFloat {program:1,name:"scale".into(),components:1,value:vec![1.]},
        Draw::ClearColor([1.,0.,0.,1.]),Draw::ReadPixels,
        Draw::ClearMask(0x4000),Draw::ReadPixels,
        Draw::Viewport {x:1,y:0,width:1,height:2},
    ]},timeout).unwrap();
    assert!(i32::from_le_bytes(replies[0][8..12].try_into().unwrap()) >= 16);
    let limit = i32::from_le_bytes(replies[1][8..12].try_into().unwrap());
    assert!((64..=4096).contains(&limit));
    assert!(i32::from_le_bytes(replies[2][8..12].try_into().unwrap()) > 0);
    assert_eq!(replies[3], 1i32.to_le_bytes());
    assert_eq!(&replies[4][12..17], b"scale");
    assert!(i32::from_le_bytes(replies[5][..4].try_into().unwrap()) >= 0);
    assert_eq!(replies[6], (-1i32).to_le_bytes());
    assert_eq!(replies[7], vec![0; 16]);
    assert_eq!(replies[8], [255, 0, 0, 255].repeat(4));
    session.resize(3, 1, timeout).unwrap();
    let replies = session
        .execute(
            &Batch {
                width: 3,
                height: 1,
                commands: vec![
                    Draw::ReadPixels,
                    Draw::ProgramParameter {
                        id: 1,
                        pname: 0x8b82,
                    },
                    Draw::GetParameter(0x0ba2),
                    Draw::ClearMask(0x4000),
                    Draw::ReadPixels,
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(replies[0], vec![0; 12]);
    assert_eq!(replies[1], 1i32.to_le_bytes());
    let viewport: Vec<i32> = replies[2][8..24]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| i32::from_le_bytes(*b))
        .collect();
    assert_eq!(viewport, vec![1, 0, 1, 2]);
    assert_eq!(replies[3], [255, 0, 0, 255].repeat(3));
    let result = session
        .execute_with_status(
            &Batch {
                width: 3,
                height: 1,
                commands: vec![
                    Draw::GetParameter(0),
                    Draw::GetError,
                    Draw::ScissorTest(true),
                    Draw::Scissor {
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 0,
                    },
                    Draw::ColorMask([false; 4]),
                    Draw::DepthMask(false),
                    Draw::DepthClearValue(0.5),
                    Draw::ResetDrawingBuffer,
                    Draw::ReadPixels,
                    Draw::GetParameter(0x0c23),
                    Draw::GetParameter(0x0b72),
                    Draw::GetParameter(0x0c11),
                    Draw::GetParameter(0x0b73),
                    Draw::GetParameter(0x0c22),
                    Draw::ReadPixelsRect {
                        x: -1,
                        y: 0,
                        width: 4,
                        height: 1,
                    },
                    Draw::ReadPixelsRect {
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 0,
                    },
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(result.errors.len(), 1);
    assert_eq!(result.errors[0].code, 0x0500);
    assert!(result.replies[0].is_empty());
    assert_eq!(result.replies[1], 0x0500u32.to_le_bytes());
    assert_eq!(result.replies[2], vec![0; 12]);
    assert_eq!(&result.replies[3][8..24], &[0; 16]);
    assert_eq!(&result.replies[4][8..12], &[0; 4]);
    assert_eq!(&result.replies[5][8..12], &1u32.to_le_bytes());
    assert_eq!(&result.replies[6][8..12], &0.5f32.to_le_bytes());
    assert_eq!(&result.replies[7][8..12], &1f32.to_le_bytes());
    assert_eq!(result.replies[8], vec![0; 16]);
    assert!(result.replies[9].is_empty());
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn webgl_context_options_preserve_depth_and_stencil_through_resize() {
    use obscura_webgl::{Session, WebGlAttributes, protocol::{Batch, Command}};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    for alpha in [false, true] {
        for depth in [false, true] {
            for stencil in [false, true] {
                let mut session = Session::start_webgl_with_options(
                    std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
                    std::path::Path::new(&runtime), 1, 1, timeout,
                    WebGlAttributes { alpha, depth, stencil },
                ).unwrap();
                for width in [1, 2] {
                    if width == 2 { session.resize(width, 1, timeout).unwrap(); }
                    let replies = session.execute(&Batch {
                        width, height: 1,
                        commands: vec![Command::GetParameter(0x0d55),
                            Command::GetParameter(0x0d56), Command::GetParameter(0x0d57),
                            Command::ReadPixels],
                    }, timeout).unwrap();
                    let bits = |index: usize| u32::from_le_bytes(replies[index][8..12].try_into().unwrap());
                    assert_eq!(bits(0), if alpha { 8 } else { 0 });
                    assert!(if depth { bits(1) >= 16 } else { bits(1) == 0 });
                    assert_eq!(bits(2), if stencil { 8 } else { 0 });
                    assert_eq!(replies[3], [0, 0, 0, if alpha { 0 } else { 255 }].repeat(width as usize));
                }
            }
        }
    }
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn webgl_disabled_alpha_and_depth_are_absent_and_resize_stays_opaque() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start_webgl_with_attributes(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        1,
        1,
        timeout,
        false,
        false,
    )
    .unwrap();
    let replies = session
        .execute(
            &Batch {
                width: 1,
                height: 1,
                commands: vec![
                    Draw::GetParameter(0x0d55),
                    Draw::GetParameter(0x0d56),
                    Draw::ReadPixels,
                    Draw::Clear([1., 0., 0., 0.]),
                    Draw::ReadPixels,
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(&replies[0][8..12], &0i32.to_le_bytes());
    assert_eq!(&replies[1][8..12], &0i32.to_le_bytes());
    assert_eq!(replies[2], vec![0, 0, 0, 255]);
    assert_eq!(replies[3], vec![255, 0, 0, 255]);
    session.resize(2, 1, timeout).unwrap();
    assert_eq!(
        session
            .execute(
                &Batch {
                    width: 2,
                    height: 1,
                    commands: vec![Draw::ReadPixels]
                },
                timeout
            )
            .unwrap(),
        vec![[0, 0, 0, 255].repeat(2)]
    );
    let mut commands = vec![];
    for (id, kind, source) in [
        (
            1,
            0x8b31,
            "attribute vec2 pos; void main(){gl_Position=vec4(pos,0.,1.);}",
        ),
        (
            2,
            0x8b30,
            "precision mediump float; void main(){gl_FragColor=vec4(0.,1.,0.,0.25);}",
        ),
    ] {
        commands.extend([
            Draw::CreateShader { id, kind },
            Draw::ShaderSource {
                id,
                source: source.into(),
            },
            Draw::CompileShader(id),
        ]);
    }
    commands.extend([
        Draw::CreateProgram(1),
        Draw::AttachShader {
            program: 1,
            shader: 1,
        },
        Draw::AttachShader {
            program: 1,
            shader: 2,
        },
        Draw::BindAttribLocation {
            program: 1,
            index: 0,
            name: "pos".into(),
        },
        Draw::LinkProgram(1),
        Draw::UseProgram(1),
        Draw::CreateBuffer(1),
        Draw::BufferData {
            id: 1,
            data: [-1f32, -1., 3., -1., -1., 3.]
                .into_iter()
                .flat_map(f32::to_ne_bytes)
                .collect(),
        },
        Draw::VertexAttribPointer {
            index: 0,
            buffer: 1,
            size: 2,
            stride: 0,
            offset: 0,
        },
        Draw::EnableVertexAttrib {
            index: 0,
            enabled: true,
        },
        Draw::ColorMask([true; 4]),
        Draw::GetParameter(0x0c23),
        Draw::Blend(true),
        Draw::BlendFuncSeparate {
            src_rgb: 0x0304,
            dst_rgb: 0,
            src_alpha: 1,
            dst_alpha: 0,
        },
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::ReadPixelsRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        Draw::CreateTexture(1),
        Draw::BindTexture2D { unit: 0, id: 1 },
        Draw::TextureImage2D {
            unit: 0,
            width: 1,
            height: 1,
            data: vec![0; 4],
        },
        Draw::CreateFramebuffer(1),
        Draw::BindFramebuffer(1),
        Draw::FramebufferTexture2D(1),
        Draw::Clear([0., 0., 1., 0.]),
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::ReadPixelsRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        Draw::DeleteFramebuffer(1),
        Draw::Clear([1., 0., 0., 0.]),
        Draw::ReadPixelsRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        Draw::ResetDrawingBuffer,
        Draw::ReadPixelsRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
    ]);
    let replies = session
        .execute(
            &Batch {
                width: 2,
                height: 1,
                commands,
            },
            timeout,
        )
        .unwrap();
    assert_eq!(&replies[0][20..24], &1u32.to_le_bytes());
    assert_eq!(replies[1], vec![0, 255, 0, 255]);
    assert_eq!(replies[2], vec![0, 0, 0, 64]);
    assert_eq!(replies[3], vec![255, 0, 0, 255]);
    assert_eq!(replies[4], vec![0, 0, 0, 255]);
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn texture_patch_preserves_pixels_binding_and_recovers_from_bounds_errors() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        3,
        2,
        timeout,
    )
    .unwrap();
    let patch = |x, y, width, height, data| Draw::TextureSubImage2D {
        unit: 3,
        x,
        y,
        width,
        height,
        data,
    };
    let red = [255, 0, 0, 255].repeat(6);
    let result = session
        .execute_with_status(
            &Batch {
                width: 3,
                height: 2,
                commands: vec![
                    Draw::CreateTexture(1),
                    Draw::BindTexture2D { unit: 3, id: 1 },
                    Draw::TextureImage2D {
                        unit: 3,
                        width: 3,
                        height: 2,
                        data: red.clone(),
                    },
                    Draw::CreateFramebuffer(1),
                    Draw::BindFramebuffer(1),
                    Draw::FramebufferTexture2D(1),
                    Draw::CreateTexture(2),
                    Draw::BindTexture2D { unit: 0, id: 2 },
                    Draw::TextureImage2D {
                        unit: 0,
                        width: 3,
                        height: 2,
                        data: vec![255; 24],
                    },
                    patch(1, 0, 1, 2, vec![0, 255, 0, 255, 0, 0, 255, 255]),
                    Draw::ReadPixels,
                    patch(3, 0, 1, 1, vec![0; 4]),
                    Draw::GetError,
                    patch(-1, 0, 1, 1, vec![0; 4]),
                    Draw::GetError,
                    patch(3, 2, 0, 0, vec![]),
                    Draw::GetError,
                    patch(4, 2, 0, 0, vec![]),
                    Draw::GetError,
                    Draw::ReadPixels,
                    patch(0, 1, 1, 1, vec![255, 255, 0, 255]),
                    Draw::ReadPixels,
                    Draw::FramebufferTexture2D(2),
                    Draw::ReadPixels,
                    patch(0, 2, 1, 1, vec![0; 4]),
                    Draw::GetError,
                    patch(i32::MAX, 0, 1, 1, vec![0; 4]),
                    Draw::GetError,
                    patch(3, 0, 0, 2, vec![]),
                    Draw::GetError,
                    Draw::CreateTexture(3),
                    Draw::BindTexture2D { unit: 3, id: 3 },
                    patch(0, 0, 0, 0, vec![]),
                    Draw::GetError,
                    patch(0, 0, 1, 1, vec![0; 4]),
                    Draw::GetError,
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        result
            .errors
            .iter()
            .map(|e| (e.command_index, e.code))
            .collect::<Vec<_>>(),
        vec![
            (11, 0x0501),
            (13, 0x0501),
            (17, 0x0501),
            (24, 0x0501),
            (26, 0x0501),
            (32, 0x0502),
            (34, 0x0502)
        ]
    );
    let mut patched = red;
    patched[4..8].copy_from_slice(&[0, 255, 0, 255]);
    patched[16..20].copy_from_slice(&[0, 0, 255, 255]);
    let mut updated = patched.clone();
    updated[12..16].copy_from_slice(&[255, 255, 0, 255]);
    assert_eq!(
        result.replies,
        vec![
            patched.clone(),
            0x0501u32.to_le_bytes().to_vec(),
            0x0501u32.to_le_bytes().to_vec(),
            0u32.to_le_bytes().to_vec(),
            0x0501u32.to_le_bytes().to_vec(),
            patched,
            updated,
            vec![255; 24],
            0x0501u32.to_le_bytes().to_vec(),
            0x0501u32.to_le_bytes().to_vec(),
            0u32.to_le_bytes().to_vec(),
            0x0502u32.to_le_bytes().to_vec(),
            0x0502u32.to_le_bytes().to_vec()
        ]
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn drawing_buffer_read_preserves_incomplete_framebuffer_binding() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        1,
        1,
        timeout,
    )
    .unwrap();
    let result = session
        .execute_with_status(
            &Batch {
                width: 1,
                height: 1,
                commands: vec![
                    Draw::Clear([0., 1., 0., 1.]),
                    Draw::ReadDrawingBuffer,
                    Draw::CreateFramebuffer(1),
                    Draw::BindFramebuffer(1),
                    Draw::ReadDrawingBuffer,
                    Draw::ReadPixels,
                    Draw::GetError,
                    Draw::DeleteFramebuffer(1),
                    Draw::Clear([1., 0., 0., 1.]),
                    Draw::ReadDrawingBuffer,
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        result.errors,
        vec![obscura_webgl::CommandError {
            command_index: 5,
            code: 0x0506
        }]
    );
    assert_eq!(
        result.replies,
        vec![
            vec![0, 255, 0, 255],
            vec![0, 255, 0, 255],
            vec![],
            0x0506u32.to_le_bytes().to_vec(),
            vec![255, 0, 0, 255]
        ]
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn rejected_native_operation_keeps_the_session_usable() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        1,
        1,
        timeout,
    )
    .unwrap();
    session
        .execute(
            &Batch {
                width: 1,
                height: 1,
                commands: vec![Draw::Clear([0., 1., 0., 1.]), Draw::CreateProgram(1)],
            },
            timeout,
        )
        .unwrap();
    assert!(
        session
            .execute(
                &Batch {
                    width: 1,
                    height: 1,
                    commands: vec![Draw::UseProgram(1)]
                },
                timeout
            )
            .is_err()
    );
    let pixels = session
        .execute(
            &Batch {
                width: 1,
                height: 1,
                commands: vec![
                    Draw::ReadPixels,
                    Draw::Clear([1., 0., 0., 1.]),
                    Draw::ReadPixels,
                ],
            },
            timeout,
        )
        .expect("GL validation must not kill the context");
    assert_eq!(pixels, vec![vec![0, 255, 0, 255], vec![255, 0, 0, 255]]);
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn rejected_binding_state_reports_gl_errors_without_losing_resources() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        1,
        1,
        timeout,
    )
    .unwrap();
    let result = session
        .execute_with_status(
            &Batch {
                width: 1,
                height: 1,
                commands: vec![
                    Draw::DrawArrays {
                        mode: 4,
                        first: 0,
                        count: 3,
                    },
                    Draw::FramebufferTexture2D(0),
                    Draw::FramebufferDepthBuffer(0),
                    Draw::CreateBuffer(1),
                    Draw::BufferData {
                        id: 1,
                        data: vec![0; 4],
                    },
                    Draw::IndexBufferData {
                        id: 1,
                        data: vec![1; 4],
                    },
                    Draw::BufferData {
                        id: 1,
                        data: vec![2; 4],
                    },
                    Draw::CreateProgram(1),
                    Draw::Uniform1i {
                        program: 1,
                        name: "value".into(),
                        value: 0,
                    },
                    Draw::GetError,
                    Draw::GetError,
                    Draw::Clear([1., 0., 0., 1.]),
                    Draw::ReadPixels,
                ],
            },
            timeout,
        )
        .expect("state validation must not kill the context");
    assert_eq!(
        result
            .errors
            .iter()
            .map(|e| (e.command_index, e.code))
            .collect::<Vec<_>>(),
        vec![
            (0, 0x0502),
            (1, 0x0502),
            (2, 0x0502),
            (5, 0x0502),
            (8, 0x0502)
        ]
    );
    assert_eq!(
        result.replies,
        vec![
            0x0502u32.to_le_bytes().to_vec(),
            vec![0; 4],
            vec![255, 0, 0, 255]
        ]
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn native_error_flags_survive_batches_and_failed_readbacks_are_not_pixels() {
    use obscura_webgl::{
        CommandError,
        protocol::{Batch, Command as Draw},
    };
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        1,
        1,
        timeout,
    )
    .unwrap();
    let first = session
        .execute_with_status(
            &Batch {
                width: 1,
                height: 1,
                commands: vec![
                    Draw::CreateProgram(1),
                    Draw::UseProgram(1),
                    Draw::UseProgram(1),
                    Draw::EnableVertexAttrib {
                        index: u32::MAX,
                        enabled: true,
                    },
                    Draw::Clear([0., 1., 0., 1.]),
                    Draw::ReadPixels,
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        first.errors,
        vec![
            CommandError {
                command_index: 1,
                code: 0x0502
            },
            CommandError {
                command_index: 2,
                code: 0x0502
            },
            CommandError {
                command_index: 3,
                code: 0x0501
            }
        ]
    );
    assert_eq!(first.replies, vec![vec![0, 255, 0, 255]]);
    let errors = session
        .execute(
            &Batch {
                width: 1,
                height: 1,
                commands: vec![Draw::GetError, Draw::GetError, Draw::GetError],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        errors,
        [0x0501u32, 0x0502, 0].map(|code| code.to_le_bytes().to_vec())
    );
    let second = session
        .execute_with_status(
            &Batch {
                width: 1,
                height: 1,
                commands: vec![
                    Draw::CreateFramebuffer(1),
                    Draw::BindFramebuffer(1),
                    Draw::Clear([1.; 4]),
                    Draw::ReadPixels,
                    Draw::GetError,
                    Draw::GetError,
                    Draw::BindFramebuffer(0),
                    Draw::ReadPixels,
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        second.errors,
        vec![
            CommandError {
                command_index: 2,
                code: 0x0506
            },
            CommandError {
                command_index: 3,
                code: 0x0506
            }
        ]
    );
    assert_eq!(
        second.replies,
        vec![
            vec![],
            0x0506u32.to_le_bytes().to_vec(),
            vec![0; 4],
            vec![0, 255, 0, 255]
        ]
    );
    let compiled = session
        .execute(
            &Batch {
                width: 1,
                height: 1,
                commands: vec![
                    Draw::CreateShader {
                        id: 1,
                        kind: 0x8b31,
                    },
                    Draw::ShaderSource {
                        id: 1,
                        source: "not a shader".into(),
                    },
                    Draw::CompileShader(1),
                    Draw::ShaderStatus(1),
                    Draw::GetError,
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(compiled, vec![vec![0; 4], vec![0; 4]]);
    let invalid = Batch {
        width: 1,
        height: 1,
        commands: vec![Draw::UseProgram(99)],
    };
    assert!(session.execute_with_status(&invalid, timeout).is_err());
    assert!(
        session
            .execute(
                &Batch {
                    width: 1,
                    height: 1,
                    commands: vec![Draw::ReadPixels]
                },
                timeout
            )
            .unwrap_err()
            .to_string()
            .contains("closed")
    );
}

#[path = "support/raster.rs"]
mod raster;

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn session_raster_state_clips_clears_draws_and_preserves_masked_channels() {
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let pixels = raster::probe(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
    )
    .unwrap();
    let blue = [0, 0, 255, 255];
    let red = [255, 0, 0, 255];
    let expected = serde_json::json!({
        "masked_clear": ([[255, 0, 255, 255], blue, blue, blue].concat()),
        "masked_green_blue": ([[255, 255, 0, 255], blue, blue, blue].concat()),
        "alpha_only": ([[255, 255, 0, 0], blue, blue, blue].concat()),
        "negative_clip": ([[255; 4], blue, blue, blue].concat()),
        "empty_clip": ([[255; 4], blue, blue, blue].concat()),
        "clear_ignores_viewport": blue.repeat(4),
        "clipped_draw": ([blue, blue, blue, red].concat()),
        "masked_draw": ([blue, blue, blue, red].concat()),
        "back_ccw": red.repeat(4), "back_cw": blue.repeat(4),
        "front_cw": red.repeat(4), "both": blue.repeat(4), "cull_disabled": red.repeat(4),
    });
    assert_eq!(pixels, expected);
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn session_blends_color_and_alpha_independently() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        2,
        2,
        timeout,
    )
    .unwrap();
    let mut commands = vec![];
    for (id, kind, source) in [
        (
            1,
            0x8b31,
            "attribute vec2 pos; void main(){gl_Position=vec4(pos,0.,1.);}",
        ),
        (
            2,
            0x8b30,
            "precision mediump float; uniform vec4 tint; void main(){gl_FragColor=tint;}",
        ),
    ] {
        commands.extend([
            Draw::CreateShader { id, kind },
            Draw::ShaderSource {
                id,
                source: source.into(),
            },
            Draw::CompileShader(id),
        ]);
    }
    commands.extend([
        Draw::CreateProgram(1),
        Draw::AttachShader {
            program: 1,
            shader: 1,
        },
        Draw::AttachShader {
            program: 1,
            shader: 2,
        },
        Draw::BindAttribLocation {
            program: 1,
            index: 0,
            name: "pos".into(),
        },
        Draw::LinkProgram(1),
        Draw::UseProgram(1),
        Draw::CreateBuffer(1),
        Draw::BufferData {
            id: 1,
            data: [-1f32, -1., 3., -1., -1., 3.]
                .into_iter()
                .flat_map(f32::to_ne_bytes)
                .collect(),
        },
        Draw::VertexAttribPointer {
            index: 0,
            buffer: 1,
            size: 2,
            stride: 0,
            offset: 0,
        },
        Draw::EnableVertexAttrib {
            index: 0,
            enabled: true,
        },
    ]);
    session
        .execute(
            &Batch {
                width: 2,
                height: 2,
                commands,
            },
            timeout,
        )
        .unwrap();
    // Literal expectations use a one-byte tolerance for normalized RGBA8 rounding.
    let cases = [
        (
            false,
            [0x0302, 0x0303, 1, 0x0303],
            [0x8006, 0x8006],
            [0.; 4],
            [0., 0., 1., 0.5],
            [1., 0., 0., 0.5],
            [255u8, 0, 0, 128],
        ),
        (
            true,
            [0x0302, 0x0303, 1, 0x0303],
            [0x8006, 0x8006],
            [0.; 4],
            [0., 0., 1., 0.5],
            [1., 0., 0., 0.5],
            [128, 0, 128, 192],
        ),
        (
            true,
            [1, 1, 1, 1],
            [0x800a, 0x800b],
            [0.; 4],
            [0.25, 0.5, 0.75, 1.],
            [1., 0.5, 0.25, 0.5],
            [191, 0, 0, 128],
        ),
        (
            true,
            [1, 1, 1, 1],
            [0x800b, 0x800a],
            [0.; 4],
            [0.25, 0.5, 0.75, 1.],
            [1., 0.5, 0.25, 0.5],
            [0, 0, 128, 0],
        ),
        (
            true,
            [0x8001, 0x8002, 1, 0],
            [0x8006, 0x8006],
            [2., -1., 0.25, 0.75],
            [0.25, 0.5, 0.75, 1.],
            [1., 1., 1., 0.5],
            [255, 128, 207, 128],
        ),
        (
            true,
            [0x8003, 0x8004, 1, 0],
            [0x8006, 0x8006],
            [1., 0., 0.25, 0.75],
            [0., 0., 1., 1.],
            [1., 1., 1., 0.5],
            [191, 191, 255, 128],
        ),
    ];
    for (index, (enabled, factors, equations, constant, background, tint, expected)) in
        cases.into_iter().enumerate()
    {
        let commands = vec![
            Draw::Blend(enabled),
            Draw::BlendFuncSeparate {
                src_rgb: factors[0],
                dst_rgb: factors[1],
                src_alpha: factors[2],
                dst_alpha: factors[3],
            },
            Draw::BlendEquationSeparate {
                rgb: equations[0],
                alpha: equations[1],
            },
            Draw::BlendColor(constant),
            Draw::Clear(background),
            Draw::Uniform4f {
                program: 1,
                name: "tint".into(),
                value: tint,
            },
            Draw::DrawArrays {
                mode: 4,
                first: 0,
                count: 3,
            },
            Draw::ReadPixels,
        ];
        let replies = session
            .execute(
                &Batch {
                    width: 2,
                    height: 2,
                    commands,
                },
                timeout,
            )
            .unwrap();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].len(), 16);
        for pixel in replies[0].as_chunks::<4>().0 {
            assert!(
                pixel
                    .iter()
                    .zip(expected)
                    .all(|(actual, expected)| actual.abs_diff(expected) <= 1),
                "case {index}: {pixel:?}, expected {expected:?}"
            );
        }
    }
    let invalid = Batch {
        width: 2,
        height: 2,
        commands: vec![Draw::BlendFuncSeparate {
            src_rgb: 0x8001,
            dst_rgb: 0x8003,
            src_alpha: 1,
            dst_alpha: 0,
        }],
    };
    assert!(session.execute(&invalid, timeout).is_err());
    let replies = session
        .execute(
            &Batch {
                width: 2,
                height: 2,
                commands: vec![
                    Draw::Clear([0., 1., 0., 1.]),
                    Draw::ReadPixels,
                    Draw::Blend(false),
                    Draw::DrawArrays {
                        mode: 4,
                        first: 0,
                        count: 3,
                    },
                    Draw::ReadPixels,
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(replies[0], [0, 255, 0, 255].repeat(4));
    for pixel in replies[1].as_chunks::<4>().0 {
        assert_eq!(&pixel[..3], &[255, 255, 255]);
        assert!(pixel[3].abs_diff(128) <= 1);
    }
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn session_depth_attachment_controls_occlusion_clearing_and_write_mask() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        2,
        2,
        timeout,
    )
    .unwrap();
    let mut commands = vec![];
    for (id, kind, source) in [
        (
            1,
            0x8b31,
            "attribute vec2 pos; uniform vec4 offset; void main(){gl_Position=vec4(pos,0.,1.)+offset;}",
        ),
        (
            2,
            0x8b30,
            "precision mediump float; uniform vec4 tint; void main(){gl_FragColor=tint;}",
        ),
    ] {
        commands.extend([
            Draw::CreateShader { id, kind },
            Draw::ShaderSource {
                id,
                source: source.into(),
            },
            Draw::CompileShader(id),
        ]);
    }
    commands.extend([
        Draw::CreateProgram(1),
        Draw::AttachShader {
            program: 1,
            shader: 1,
        },
        Draw::AttachShader {
            program: 1,
            shader: 2,
        },
        Draw::BindAttribLocation {
            program: 1,
            index: 0,
            name: "pos".into(),
        },
        Draw::LinkProgram(1),
        Draw::UseProgram(1),
        Draw::CreateBuffer(1),
        Draw::BufferData {
            id: 1,
            data: [-1f32, -1., 3., -1., -1., 3.]
                .into_iter()
                .flat_map(f32::to_ne_bytes)
                .collect(),
        },
        Draw::VertexAttribPointer {
            index: 0,
            buffer: 1,
            size: 2,
            stride: 0,
            offset: 0,
        },
        Draw::EnableVertexAttrib {
            index: 0,
            enabled: true,
        },
        Draw::CreateTexture(1),
        Draw::BindTexture2D { unit: 0, id: 1 },
        Draw::TextureImage2D {
            unit: 0,
            width: 2,
            height: 2,
            data: vec![0; 16],
        },
        Draw::CreateFramebuffer(1),
        Draw::BindFramebuffer(1),
        Draw::FramebufferTexture2D(1),
        Draw::CreateDepthBuffer(1),
        Draw::DepthBufferStorage {
            id: 1,
            width: 2,
            height: 2,
        },
        Draw::FramebufferDepthBuffer(1),
        Draw::FramebufferStatus,
        Draw::ClearDepth(1.),
        Draw::DepthTest(true),
        Draw::DepthFunc(0x0201),
        Draw::Uniform4f {
            program: 1,
            name: "offset".into(),
            value: [0., 0., -0.5, 0.],
        },
        Draw::Uniform4f {
            program: 1,
            name: "tint".into(),
            value: [1., 0., 0., 1.],
        },
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::Uniform4f {
            program: 1,
            name: "offset".into(),
            value: [0., 0., 0.5, 0.],
        },
        Draw::Uniform4f {
            program: 1,
            name: "tint".into(),
            value: [0., 0., 1., 1.],
        },
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::ReadPixels,
    ]);
    assert_eq!(
        session
            .execute(
                &Batch {
                    width: 2,
                    height: 2,
                    commands
                },
                timeout
            )
            .unwrap(),
        vec![0x8cd5u32.to_le_bytes().to_vec(), [255, 0, 0, 255].repeat(4)]
    );
    let commands = vec![
        Draw::DepthMask(false),
        Draw::ClearDepth(1.),
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::ReadPixels,
        Draw::DepthMask(true),
        Draw::ClearDepth(1.),
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::ReadPixels,
        Draw::DepthFunc(0x0204),
        Draw::Uniform4f {
            program: 1,
            name: "offset".into(),
            value: [0., 0., -0.5, 0.],
        },
        Draw::Uniform4f {
            program: 1,
            name: "tint".into(),
            value: [0., 1., 0., 1.],
        },
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::ReadPixels,
        Draw::DepthTest(false),
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::ReadPixels,
        Draw::DeleteDepthBuffer(1),
        Draw::FramebufferStatus,
    ];
    assert_eq!(
        session
            .execute(
                &Batch {
                    width: 2,
                    height: 2,
                    commands
                },
                timeout
            )
            .unwrap(),
        vec![
            [255, 0, 0, 255].repeat(4),
            [0, 0, 255, 255].repeat(4),
            [0, 0, 255, 255].repeat(4),
            [0, 255, 0, 255].repeat(4),
            0x8cd5u32.to_le_bytes().to_vec()
        ]
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn session_renders_to_texture_then_samples_it_on_default_framebuffer() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        2,
        2,
        timeout,
    )
    .unwrap();
    let mut commands = vec![];
    for (id, kind, source) in [
        (
            1,
            0x8b31,
            "attribute vec2 pos; void main(){gl_Position=vec4(pos,0.,1.);}",
        ),
        (
            2,
            0x8b30,
            "precision mediump float; void main(){gl_FragColor=vec4(step(1.,gl_FragCoord.x),step(1.,gl_FragCoord.y),0.,1.);}",
        ),
        (
            3,
            0x8b30,
            "precision mediump float; uniform sampler2D tex; void main(){gl_FragColor=texture2D(tex,gl_FragCoord.xy/vec2(2.));}",
        ),
    ] {
        commands.extend([
            Draw::CreateShader { id, kind },
            Draw::ShaderSource {
                id,
                source: source.into(),
            },
            Draw::CompileShader(id),
        ]);
    }
    for (id, fragment) in [(1, 2), (2, 3)] {
        commands.extend([
            Draw::CreateProgram(id),
            Draw::AttachShader {
                program: id,
                shader: 1,
            },
            Draw::AttachShader {
                program: id,
                shader: fragment,
            },
            Draw::BindAttribLocation {
                program: id,
                index: 0,
                name: "pos".into(),
            },
            Draw::LinkProgram(id),
        ]);
    }
    commands.extend([
        Draw::CreateBuffer(1),
        Draw::BufferData {
            id: 1,
            data: [-1f32, -1., 3., -1., -1., 3.]
                .into_iter()
                .flat_map(f32::to_ne_bytes)
                .collect(),
        },
        Draw::VertexAttribPointer {
            index: 0,
            buffer: 1,
            size: 2,
            stride: 0,
            offset: 0,
        },
        Draw::EnableVertexAttrib {
            index: 0,
            enabled: true,
        },
        Draw::CreateTexture(1),
        Draw::BindTexture2D { unit: 0, id: 1 },
        Draw::TextureImage2D {
            unit: 0,
            width: 2,
            height: 2,
            data: vec![0; 16],
        },
        Draw::TextureParameter {
            unit: 0,
            pname: 0x2801,
            value: 0x2600,
        },
        Draw::CreateFramebuffer(1),
        Draw::BindFramebuffer(1),
        Draw::FramebufferStatus,
        Draw::FramebufferTexture2D(1),
        Draw::FramebufferStatus,
        Draw::UseProgram(1),
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::ReadPixels,
        Draw::BindFramebuffer(0),
        Draw::ReadPixels,
        Draw::UseProgram(2),
        Draw::Uniform1i {
            program: 2,
            name: "tex".into(),
            value: 0,
        },
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::ReadPixels,
        Draw::DeleteFramebuffer(1),
        Draw::FramebufferStatus,
    ]);
    let pixels = vec![
        0, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 255, 255, 0, 255,
    ];
    assert_eq!(
        session
            .execute(
                &Batch {
                    width: 2,
                    height: 2,
                    commands
                },
                timeout
            )
            .unwrap(),
        vec![
            0x8cd7u32.to_le_bytes().to_vec(),
            0x8cd5u32.to_le_bytes().to_vec(),
            pixels.clone(),
            vec![0; 16],
            pixels,
            0x8cd5u32.to_le_bytes().to_vec(),
        ]
    );
    assert!(
        session
            .execute(
                &Batch {
                    width: 2,
                    height: 2,
                    commands: vec![Draw::BindFramebuffer(1)]
                },
                timeout
            )
            .is_err()
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn session_transforms_indexed_geometry_with_matrix_arrays_and_viewports() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        4,
        4,
        timeout,
    )
    .unwrap();
    let scale = [
        1., 0., 0., 0., 0., 0.5, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ];
    let translate = [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0.5, 0., 1.,
    ];
    let mut commands = vec![];
    for (id, kind, source) in [
        (
            1,
            0x8b31,
            "attribute vec2 pos; uniform mat2 basis; uniform mat3 project; uniform mat4 model[2]; void main(){vec3 p=project*vec3(basis*pos,1.);gl_Position=model[1]*model[0]*vec4(p.xy,0.,1.);}",
        ),
        (
            2,
            0x8b30,
            "precision mediump float; void main(){gl_FragColor=vec4(1.);}",
        ),
    ] {
        commands.extend([
            Draw::CreateShader { id, kind },
            Draw::ShaderSource {
                id,
                source: source.into(),
            },
            Draw::CompileShader(id),
        ]);
    }
    commands.extend([
        Draw::CreateProgram(1),
        Draw::AttachShader {
            program: 1,
            shader: 1,
        },
        Draw::AttachShader {
            program: 1,
            shader: 2,
        },
        Draw::BindAttribLocation {
            program: 1,
            index: 0,
            name: "pos".into(),
        },
        Draw::LinkProgram(1),
        Draw::UseProgram(1),
        Draw::UniformMatrix {
            program: 1,
            name: "basis".into(),
            dimension: 2,
            transpose: false,
            value: vec![0.5, 0., 0., 1.],
        },
        Draw::UniformMatrix {
            program: 1,
            name: "project".into(),
            dimension: 3,
            transpose: false,
            value: vec![1., 0., 0., 0., 1., 0., 0.5, 0., 1.],
        },
        Draw::UniformMatrix {
            program: 1,
            name: "model".into(),
            dimension: 4,
            transpose: false,
            value: [scale, translate].concat(),
        },
        Draw::CreateBuffer(1),
        Draw::BufferData {
            id: 1,
            data: [-1f32, -1., 1., -1., -1., 1., 1., 1.]
                .into_iter()
                .flat_map(f32::to_ne_bytes)
                .collect(),
        },
        Draw::VertexAttribPointer {
            index: 0,
            buffer: 1,
            size: 2,
            stride: 0,
            offset: 0,
        },
        Draw::EnableVertexAttrib {
            index: 0,
            enabled: true,
        },
        Draw::CreateBuffer(2),
        Draw::IndexBufferData {
            id: 2,
            data: vec![0, 1, 2, 2, 1, 3],
        },
        Draw::DrawElements {
            buffer: 2,
            mode: 4,
            count: 6,
            kind: 0x1401,
            offset: 0,
        },
        Draw::ReadPixels,
    ]);
    let mut quadrant = vec![0; 64];
    for pixel in [10, 11, 14, 15] {
        quadrant[pixel * 4..pixel * 4 + 4].fill(255);
    }
    assert_eq!(
        session
            .execute(
                &Batch {
                    width: 4,
                    height: 4,
                    commands
                },
                timeout
            )
            .unwrap(),
        vec![quadrant]
    );
    let mut shifted = translate;
    shifted[13] = -0.5;
    let commands = vec![
        Draw::Viewport {
            x: -1,
            y: 1,
            width: 4,
            height: 2,
        },
        Draw::Clear([0.; 4]),
        Draw::DrawElements {
            buffer: 2,
            mode: 4,
            count: 6,
            kind: 0x1401,
            offset: 0,
        },
        Draw::ReadPixels,
        Draw::UniformMatrix {
            program: 1,
            name: "model[1]".into(),
            dimension: 4,
            transpose: false,
            value: shifted.to_vec(),
        },
        Draw::Clear([0.; 4]),
        Draw::DrawElements {
            buffer: 2,
            mode: 4,
            count: 6,
            kind: 0x1401,
            offset: 0,
        },
        Draw::ReadPixels,
        Draw::Viewport {
            x: 0,
            y: 0,
            width: 0,
            height: 4,
        },
        Draw::Clear([0.; 4]),
        Draw::DrawElements {
            buffer: 2,
            mode: 4,
            count: 6,
            kind: 0x1401,
            offset: 0,
        },
        Draw::ReadPixels,
    ];
    let mut top = vec![0; 64];
    top[36..44].fill(255);
    let mut bottom = vec![0; 64];
    bottom[20..28].fill(255);
    assert_eq!(
        session
            .execute(
                &Batch {
                    width: 4,
                    height: 4,
                    commands
                },
                timeout
            )
            .unwrap(),
        vec![top, bottom, vec![0; 64]]
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn session_draws_indexed_mesh_with_byte_and_short_indices() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        2,
        2,
        timeout,
    )
    .unwrap();
    let mut commands = vec![];
    for (id, kind, source) in [
        (
            1,
            0x8b31,
            "attribute vec2 pos; void main(){gl_Position=vec4(pos,0.,1.);}",
        ),
        (
            2,
            0x8b30,
            "precision mediump float; void main(){gl_FragColor=vec4(1.,0.,1.,1.);}",
        ),
    ] {
        commands.extend([
            Draw::CreateShader { id, kind },
            Draw::ShaderSource {
                id,
                source: source.into(),
            },
            Draw::CompileShader(id),
        ]);
    }
    commands.extend([
        Draw::CreateProgram(1),
        Draw::AttachShader {
            program: 1,
            shader: 1,
        },
        Draw::AttachShader {
            program: 1,
            shader: 2,
        },
        Draw::BindAttribLocation {
            program: 1,
            index: 0,
            name: "pos".into(),
        },
        Draw::LinkProgram(1),
        Draw::UseProgram(1),
        Draw::CreateBuffer(1),
        Draw::BufferData {
            id: 1,
            data: [-1f32, -1., 1., -1., -1., 1., 1., 1.]
                .into_iter()
                .flat_map(f32::to_ne_bytes)
                .collect(),
        },
        Draw::VertexAttribPointer {
            index: 0,
            buffer: 1,
            size: 2,
            stride: 0,
            offset: 0,
        },
        Draw::EnableVertexAttrib {
            index: 0,
            enabled: true,
        },
        Draw::CreateBuffer(2),
        Draw::IndexBufferData {
            id: 2,
            data: vec![99, 0, 1, 2, 2, 1, 3],
        },
        Draw::DrawElements {
            buffer: 2,
            mode: 4,
            count: 6,
            kind: 0x1401,
            offset: 1,
        },
        Draw::ReadPixels,
    ]);
    assert_eq!(
        session
            .execute(
                &Batch {
                    width: 2,
                    height: 2,
                    commands
                },
                timeout
            )
            .unwrap(),
        vec![[255, 0, 255, 255].repeat(4)]
    );
    let commands = vec![
        Draw::Clear([0.; 4]),
        Draw::IndexBufferData {
            id: 2,
            data: [99u16, 0, 1, 2, 2, 1, 3]
                .into_iter()
                .flat_map(u16::to_ne_bytes)
                .collect(),
        },
        Draw::DrawElements {
            buffer: 2,
            mode: 4,
            count: 6,
            kind: 0x1403,
            offset: 2,
        },
        Draw::ReadPixels,
        Draw::IndexBufferData {
            id: 2,
            data: vec![0; 12],
        },
        Draw::Clear([0.; 4]),
        Draw::DrawElements {
            buffer: 2,
            mode: 4,
            count: 6,
            kind: 0x1403,
            offset: 0,
        },
        Draw::ReadPixels,
        Draw::DeleteBuffer(2),
    ];
    assert_eq!(
        session
            .execute(
                &Batch {
                    width: 2,
                    height: 2,
                    commands
                },
                timeout
            )
            .unwrap(),
        vec![[255, 0, 255, 255].repeat(4), vec![0; 16]]
    );
    assert!(
        session
            .execute(
                &Batch {
                    width: 2,
                    height: 2,
                    commands: vec![Draw::DrawElements {
                        buffer: 2,
                        mode: 4,
                        count: 3,
                        kind: 0x1401,
                        offset: 0
                    },]
                },
                timeout
            )
            .is_err()
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn session_samples_texture_rows_and_updates_uniforms_and_sampler_binding() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        2,
        2,
        timeout,
    )
    .unwrap();
    let pixels = vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    let mut commands = vec![];
    for (id, kind, source) in [
        (
            1,
            0x8b31,
            "attribute vec2 pos; void main(){gl_Position=vec4(pos,0.,1.);}",
        ),
        (
            2,
            0x8b30,
            "precision mediump float; uniform sampler2D tex; uniform vec4 tint; void main(){gl_FragColor=texture2D(tex,gl_FragCoord.xy/vec2(2.))*tint;}",
        ),
    ] {
        commands.extend([
            Draw::CreateShader { id, kind },
            Draw::ShaderSource {
                id,
                source: source.into(),
            },
            Draw::CompileShader(id),
        ]);
    }
    commands.extend([
        Draw::CreateProgram(1),
        Draw::AttachShader {
            program: 1,
            shader: 1,
        },
        Draw::AttachShader {
            program: 1,
            shader: 2,
        },
        Draw::BindAttribLocation {
            program: 1,
            index: 0,
            name: "pos".into(),
        },
        Draw::LinkProgram(1),
        Draw::UseProgram(1),
        Draw::Uniform1i {
            program: 1,
            name: "tex".into(),
            value: 3,
        },
        Draw::Uniform4f {
            program: 1,
            name: "tint".into(),
            value: [1.; 4],
        },
        Draw::CreateBuffer(1),
        Draw::BufferData {
            id: 1,
            data: [-1f32, -1., 3., -1., -1., 3.]
                .into_iter()
                .flat_map(f32::to_ne_bytes)
                .collect(),
        },
        Draw::VertexAttribPointer {
            index: 0,
            buffer: 1,
            size: 2,
            stride: 0,
            offset: 0,
        },
        Draw::EnableVertexAttrib {
            index: 0,
            enabled: true,
        },
        Draw::CreateTexture(1),
        Draw::BindTexture2D { unit: 3, id: 1 },
        Draw::TextureImage2D {
            unit: 3,
            width: 2,
            height: 2,
            data: pixels.clone(),
        },
        Draw::TextureParameter {
            unit: 3,
            pname: 0x2801,
            value: 0x2600,
        },
        Draw::TextureParameter {
            unit: 3,
            pname: 0x2800,
            value: 0x2600,
        },
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::ReadPixels,
    ]);
    assert_eq!(
        session
            .execute(
                &Batch {
                    width: 2,
                    height: 2,
                    commands
                },
                timeout
            )
            .unwrap(),
        vec![pixels]
    );
    let commands = vec![
        Draw::CreateTexture(2),
        Draw::BindTexture2D { unit: 3, id: 2 },
        Draw::TextureImage2D {
            unit: 3,
            width: 1,
            height: 1,
            data: vec![255; 4],
        },
        Draw::TextureParameter {
            unit: 3,
            pname: 0x2801,
            value: 0x2600,
        },
        Draw::Uniform4f {
            program: 1,
            name: "tint".into(),
            value: [0., 1., 0., 1.],
        },
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::ReadPixels,
        Draw::DeleteTexture(1),
    ];
    assert_eq!(
        session
            .execute(
                &Batch {
                    width: 2,
                    height: 2,
                    commands
                },
                timeout
            )
            .unwrap(),
        vec![[0, 255, 0, 255].repeat(4)]
    );
    let commands = vec![
        Draw::TextureImage2D {
            unit: 3,
            width: 3,
            height: 1,
            data: vec![0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255],
        },
        Draw::TextureParameter {
            unit: 3,
            pname: 0x2802,
            value: 0x812f,
        },
        Draw::TextureParameter {
            unit: 3,
            pname: 0x2803,
            value: 0x812f,
        },
        Draw::Uniform4f {
            program: 1,
            name: "tint".into(),
            value: [1.; 4],
        },
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
        Draw::ReadPixels,
        Draw::DeleteTexture(2),
    ];
    assert_eq!(
        session
            .execute(
                &Batch {
                    width: 2,
                    height: 2,
                    commands
                },
                timeout
            )
            .unwrap(),
        vec![[0, 255, 0, 255, 0, 0, 255, 255].repeat(2)]
    );
    assert!(
        session
            .execute(
                &Batch {
                    width: 2,
                    height: 2,
                    commands: vec![Draw::TextureImage2D {
                        unit: 3,
                        width: 1,
                        height: 1,
                        data: vec![0; 4]
                    },]
                },
                timeout
            )
            .is_err()
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn session_draws_uploaded_vertices_and_keeps_deleted_current_program_alive() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        3,
        2,
        timeout,
    )
    .unwrap();
    let mut commands = vec![];
    for (id, kind, source) in [
        (
            1,
            0x8b31,
            "attribute vec2 pos; void main(){gl_Position=vec4(pos,0.,1.);}",
        ),
        (
            2,
            0x8b30,
            "precision mediump float; void main(){gl_FragColor=vec4(1.,0.,0.,1.);}",
        ),
    ] {
        commands.extend([
            Draw::CreateShader { id, kind },
            Draw::ShaderSource {
                id,
                source: source.into(),
            },
            Draw::CompileShader(id),
        ]);
    }
    commands.extend([
        Draw::CreateProgram(1),
        Draw::AttachShader {
            program: 1,
            shader: 1,
        },
        Draw::AttachShader {
            program: 1,
            shader: 2,
        },
        Draw::BindAttribLocation {
            program: 1,
            index: 0,
            name: "pos".into(),
        },
        Draw::LinkProgram(1),
        Draw::UseProgram(1),
        Draw::DeleteShader(1),
        Draw::DeleteShader(2),
        Draw::DeleteProgram(1),
        Draw::CreateBuffer(1),
        Draw::BufferData {
            id: 1,
            data: [
                77f32, 99., 9., 9., 66., 55., -1., -1., 66., 55., 3., -1., 66., 55., -1., 3.,
            ]
            .into_iter()
            .flat_map(f32::to_ne_bytes)
            .collect(),
        },
        Draw::VertexAttribPointer {
            index: 0,
            buffer: 1,
            size: 2,
            stride: 16,
            offset: 8,
        },
        Draw::EnableVertexAttrib {
            index: 0,
            enabled: true,
        },
        Draw::DrawArrays {
            mode: 4,
            first: 1,
            count: 3,
        },
        Draw::ReadPixels,
    ]);
    let replies = session
        .execute(
            &Batch {
                width: 3,
                height: 2,
                commands,
            },
            timeout,
        )
        .unwrap();
    assert_eq!(replies, vec![[255, 0, 0, 255].repeat(6)]);
    let replies = session
        .execute(
            &Batch {
                width: 3,
                height: 2,
                commands: vec![
                    Draw::Clear([0., 0., 0., 0.]),
                    Draw::BufferData {
                        id: 1,
                        data: [0f32; 16].into_iter().flat_map(f32::to_ne_bytes).collect(),
                    },
                    Draw::DrawArrays {
                        mode: 4,
                        first: 1,
                        count: 3,
                    },
                    Draw::ReadPixels,
                    Draw::DeleteBuffer(1),
                    Draw::UseProgram(0),
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(replies, vec![vec![0; 24]]);
    assert!(
        session
            .execute(
                &Batch {
                    width: 3,
                    height: 2,
                    commands: vec![Draw::ProgramStatus(1),]
                },
                timeout
            )
            .is_err()
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn programs_link_with_deleted_attached_shaders_and_report_link_failure() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let mut session = obscura_webgl::Session::start(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        1,
        1,
        timeout,
    )
    .unwrap();
    let mut commands = vec![];
    for (id, kind, source) in [
        (1, 0x8b31, "void main(){gl_Position=vec4(0.,0.,0.,1.);}"),
        (
            2,
            0x8b30,
            "precision mediump float; void main(){gl_FragColor=vec4(1.);}",
        ),
    ] {
        commands.extend([
            Draw::CreateShader { id, kind },
            Draw::ShaderSource {
                id,
                source: source.into(),
            },
            Draw::CompileShader(id),
        ]);
    }
    commands.extend([
        Draw::CreateProgram(1),
        Draw::AttachShader {
            program: 1,
            shader: 1,
        },
        Draw::AttachShader {
            program: 1,
            shader: 2,
        },
        Draw::DeleteShader(1),
        Draw::DeleteShader(2),
        Draw::LinkProgram(1),
        Draw::ProgramStatus(1),
        Draw::ProgramInfoLog(1),
    ]);
    let replies = session
        .execute(
            &Batch {
                width: 1,
                height: 1,
                commands,
            },
            timeout,
        )
        .unwrap();
    assert_eq!(replies[0], 1u32.to_le_bytes());
    assert_eq!(replies[1], vec![0; 4104]);
    let replies = session
        .execute(
            &Batch {
                width: 1,
                height: 1,
                commands: vec![
                    Draw::DetachShader {
                        program: 1,
                        shader: 2,
                    },
                    Draw::LinkProgram(1),
                    Draw::ProgramStatus(1),
                    Draw::ProgramInfoLog(1),
                    Draw::DeleteProgram(1),
                    Draw::CreateProgram(2),
                    Draw::DeleteProgram(2),
                ],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(replies[0], 0u32.to_le_bytes());
    let length = u32::from_le_bytes(replies[1][4..8].try_into().unwrap()) as usize;
    assert!((1..4096).contains(&length));
    assert!(replies[1][8..8 + length].iter().any(|byte| *byte != 0));
    assert!(
        session
            .execute(
                &Batch {
                    width: 1,
                    height: 1,
                    commands: vec![Draw::ShaderStatus(1)],
                },
                timeout
            )
            .is_err()
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn session_compiles_shader_sources_and_releases_handles() {
    use obscura_webgl::{
        Session,
        protocol::{Batch, Command as Gl},
    };
    use std::{path::Path, time::Duration};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let mut session = Session::start(
        Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        Path::new(&runtime),
        2,
        2,
        Duration::from_secs(10),
    )
    .unwrap();
    let batch = |commands| Batch {
        width: 2,
        height: 2,
        commands,
    };
    let result = session
        .execute(
            &batch(vec![
                Gl::CreateShader {
                    id: 1,
                    kind: 0x8b31,
                },
                Gl::ShaderSource {
                    id: 1,
                    source: "void main(){gl_Position=vec4(0.,0.,0.,1.);}".into(),
                },
                Gl::CompileShader(1),
                Gl::ShaderStatus(1),
            ]),
            Duration::from_secs(5),
        )
        .unwrap();
    assert_eq!(result, vec![vec![1, 0, 0, 0]]);
    assert_eq!(
        session
            .execute(
                &batch(vec![
                    Gl::ShaderSource {
                        id: 1,
                        source: "invalid GLSL".into()
                    },
                    Gl::CompileShader(1),
                    Gl::ShaderStatus(1),
                ]),
                Duration::from_secs(5)
            )
            .unwrap(),
        vec![vec![0, 0, 0, 0]]
    );
    let logs = session
        .execute(&batch(vec![Gl::ShaderInfoLog(1)]), Duration::from_secs(2))
        .unwrap();
    assert_eq!(logs[0].len(), 4104);
    let length = u32::from_le_bytes(logs[0][4..8].try_into().unwrap()) as usize;
    assert!((1..4096).contains(&length));
    assert!(String::from_utf8_lossy(&logs[0][8..8 + length]).contains("ERROR"));
    session
        .execute(&batch(vec![Gl::DeleteShader(1)]), Duration::from_secs(2))
        .unwrap();
    assert!(
        session
            .execute(&batch(vec![Gl::ShaderStatus(1)]), Duration::from_secs(2))
            .is_err()
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn persistent_session_retains_pixels_between_calls() {
    use obscura_webgl::{
        Session,
        protocol::{Batch, Command as Draw},
    };
    use std::{path::Path, time::Duration};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let mut session = Session::start(
        Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        Path::new(&runtime),
        7,
        5,
        Duration::from_secs(10),
    )
    .unwrap();
    let batch = |commands| Batch {
        width: 7,
        height: 5,
        commands,
    };
    assert!(
        session
            .execute(
                &batch(vec![Draw::Clear([1., 0., 0., 1.])]),
                Duration::from_secs(2)
            )
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        session
            .execute(&batch(vec![Draw::ReadPixels]), Duration::from_secs(2))
            .unwrap(),
        vec![[255, 0, 0, 255].repeat(35)]
    );
    assert!(
        session
            .execute(
                &Batch {
                    width: 8,
                    height: 5,
                    commands: vec![Draw::ReadPixels]
                },
                Duration::from_secs(2)
            )
            .is_err()
    );
    assert_eq!(
        session
            .execute(&batch(vec![Draw::ReadPixels]), Duration::from_secs(2))
            .unwrap(),
        vec![[255, 0, 0, 255].repeat(35)]
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn sandboxed_batch_preserves_context_across_commands() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let result = obscura_webgl::render(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        &Batch {
            width: 7,
            height: 5,
            commands: vec![
                Draw::ReadPixels,
                Draw::Clear([1., 0., 0., 1.]),
                Draw::ReadPixels,
                Draw::Clear([0., 1., 0., 1.]),
                Draw::ReadPixels,
            ],
        },
        std::time::Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(
        result,
        vec![
            vec![0; 140],
            [255, 0, 0, 255].repeat(35),
            [0, 255, 0, 255].repeat(35)
        ]
    );
}

#[test]
#[ignore = "requires bubblewrap namespaces and OBSCURA_WEBGL_RUNTIME_DIR"]
fn sandboxed_readback_larger_than_pipe_capacity_is_complete() {
    use obscura_webgl::protocol::{Batch, Command as Draw};
    let runtime = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR").unwrap();
    let result = obscura_webgl::render(
        std::path::Path::new(env!("CARGO_BIN_EXE_obscura-webgl-helper")),
        std::path::Path::new(&runtime),
        &Batch {
            width: 257,
            height: 129,
            commands: vec![Draw::Clear([0., 0., 1., 1.]), Draw::ReadPixels],
        },
        std::time::Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(result, vec![[0, 0, 255, 255].repeat(257 * 129)]);
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_RUNTIME_DIR containing a qualified ANGLE/SwiftShader bundle"]
fn native_helper_initializes_robust_es2_and_reads_asymmetric_pixels() {
    let runtime_dir = std::env::var_os("OBSCURA_WEBGL_RUNTIME_DIR")
        .expect("OBSCURA_WEBGL_RUNTIME_DIR must point to the pinned ANGLE runtime");
    let output = Command::new(env!("CARGO_BIN_EXE_obscura-webgl-helper"))
        .args(["--probe", "--runtime-dir"])
        .arg(runtime_dir)
        .output()
        .expect("supervised native rendering probe");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["api"], "OpenGL ES 2.0");
    assert_eq!(result["software"], true);
    assert_eq!(result["webgl_compatibility"], true);
    assert_eq!(result["robust_initialization"], true);
    assert_eq!(result["robust_access"], true);
    assert_eq!(result["client_arrays_disabled"], true);
    assert_eq!(result["width"], 3);
    assert_eq!(result["height"], 2);
    assert_eq!(
        result["rgba_bottom_up"],
        serde_json::json!([
            255, 0, 0, 255, 17, 34, 51, 255, 17, 34, 51, 255, 17, 34, 51, 255, 17, 34, 51, 255, 17,
            34, 51, 255,
        ])
    );
    assert_eq!(result["gl_error"], 0);
    assert_eq!(result["invalid_shader_rejected"], true);
    assert_eq!(
        result["textured_rgba_bottom_up"],
        serde_json::json!([
            63, 127, 191, 255, 63, 127, 191, 255, 63, 127, 191, 255, 63, 127, 191, 255, 63, 127,
            191, 255, 63, 127, 191, 255,
        ])
    );
}

#[test]
fn native_helper_rejects_commands_other_than_the_diagnostic() {
    for args in [
        vec![],
        vec!["--serve"],
        vec!["--self-test", "--runtime-dir"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_obscura-webgl-helper"))
            .args(args)
            .output()
            .expect("run WebGL helper");
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("usage:"));
    }
}

#[test]
fn native_helper_rejects_an_incomplete_runtime() {
    let runtime_dir =
        std::env::temp_dir().join(format!("obscura-webgl-missing-{}", std::process::id()));
    std::fs::create_dir_all(&runtime_dir).expect("create temporary runtime directory");
    let output = Command::new(env!("CARGO_BIN_EXE_obscura-webgl-helper"))
        .args(["--self-test", "--runtime-dir"])
        .arg(&runtime_dir)
        .output()
        .expect("run WebGL helper");
    std::fs::remove_dir_all(runtime_dir).expect("remove temporary runtime directory");

    assert!(!output.status.success());
    let expected_lib = if cfg!(target_os = "macos") {
        "libEGL.dylib"
    } else {
        "libEGL.so"
    };
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(expected_lib),
        "unexpected error: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
