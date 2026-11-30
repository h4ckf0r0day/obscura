use anyhow::Result;
use obscura_webgl::{
    Session,
    protocol::{Batch, Command as Draw},
};
use std::{path::Path, time::Duration};

pub fn probe(helper: &Path, runtime: &Path) -> Result<serde_json::Value> {
    let timeout = Duration::from_secs(10);
    let mut session = Session::start(helper, runtime, 2, 2, timeout)?;
    let mut output = serde_json::Map::new();
    let mut capture = |name: &str, mut commands: Vec<Draw>| -> Result<()> {
        commands.push(Draw::ReadPixels);
        let replies = session.execute(
            &Batch {
                width: 2,
                height: 2,
                commands,
            },
            timeout,
        )?;
        anyhow::ensure!(replies.len() == 1, "unexpected reply count");
        output.insert(name.into(), serde_json::json!(replies[0]));
        Ok(())
    };
    capture(
        "masked_clear",
        vec![
            Draw::Clear([0., 0., 1., 1.]),
            Draw::Scissor {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            Draw::ScissorTest(true),
            Draw::ColorMask([true, false, false, false]),
            Draw::Clear([1., 1., 0., 0.]),
        ],
    )?;
    capture(
        "masked_green_blue",
        vec![
            Draw::ColorMask([false, true, true, false]),
            Draw::Clear([0., 1., 0., 0.]),
        ],
    )?;
    capture(
        "alpha_only",
        vec![
            Draw::ColorMask([false, false, false, true]),
            Draw::Clear([0.; 4]),
        ],
    )?;
    capture(
        "negative_clip",
        vec![
            Draw::ColorMask([true; 4]),
            Draw::Scissor {
                x: -1,
                y: -1,
                width: 2,
                height: 2,
            },
            Draw::Clear([1.; 4]),
        ],
    )?;
    capture(
        "empty_clip",
        vec![
            Draw::Scissor {
                x: 0,
                y: 0,
                width: 0,
                height: 2,
            },
            Draw::Clear([0.; 4]),
        ],
    )?;
    capture(
        "clear_ignores_viewport",
        vec![
            Draw::ScissorTest(false),
            Draw::Viewport {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            },
            Draw::Clear([0., 0., 1., 1.]),
        ],
    )?;
    let mut setup = vec![Draw::Viewport {
        x: 0,
        y: 0,
        width: 2,
        height: 2,
    }];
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
        setup.extend([
            Draw::CreateShader { id, kind },
            Draw::ShaderSource {
                id,
                source: source.into(),
            },
            Draw::CompileShader(id),
        ]);
    }
    setup.extend([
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
        Draw::Scissor {
            x: 1,
            y: 1,
            width: 1,
            height: 1,
        },
        Draw::ScissorTest(true),
        Draw::DrawArrays {
            mode: 4,
            first: 0,
            count: 3,
        },
    ]);
    capture("clipped_draw", setup)?;
    capture(
        "masked_draw",
        vec![
            Draw::ScissorTest(false),
            Draw::ColorMask([false; 4]),
            Draw::DrawArrays {
                mode: 4,
                first: 0,
                count: 3,
            },
        ],
    )?;
    for (name, enabled, face, front) in [
        ("back_ccw", true, 0x0405, 0x0901),
        ("back_cw", true, 0x0405, 0x0900),
        ("front_cw", true, 0x0404, 0x0900),
        ("both", true, 0x0408, 0x0901),
        ("cull_disabled", false, 0x0408, 0x0901),
    ] {
        capture(
            name,
            vec![
                Draw::ColorMask([true; 4]),
                Draw::Clear([0., 0., 1., 1.]),
                Draw::Cull(enabled),
                Draw::CullFace(face),
                Draw::FrontFace(front),
                Draw::DrawArrays {
                    mode: 4,
                    first: 0,
                    count: 3,
                },
            ],
        )?;
    }
    Ok(serde_json::Value::Object(output))
}
