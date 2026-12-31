//! Integration tests for WebGL 2.0 extended wire commands (`texStorage2D`,
//! `blitFramebuffer`, `texImage3D`, occlusion/transform-feedback queries) and
//! bounded GPU resource caps.

use obscura_webgl::protocol::{
    Batch, Command, MAX_BUFFERS, MAX_BUFFER_BYTES, MAX_QUERIES, MAX_REQUEST_BYTES, MAX_TEXTURES,
    MAX_TEXTURE_UPLOAD_BYTES, MAX_TOTAL_GPU_BYTES,
};

#[test]
fn webgl2_resource_caps_remain_bounded() {
    assert_eq!(MAX_BUFFERS, 2048);
    assert_eq!(MAX_TEXTURES, 512);
    assert!(MAX_QUERIES >= 64);
    assert_eq!(MAX_BUFFER_BYTES, 4 * 1024 * 1024);
    assert_eq!(MAX_TEXTURE_UPLOAD_BYTES, 4 * 1024 * 1024);
    assert_eq!(MAX_REQUEST_BYTES, 8 * 1024 * 1024);
    assert_eq!(MAX_TOTAL_GPU_BYTES, 64 * 1024 * 1024);
}

#[test]
fn webgl2_extended_commands_round_trip_through_wire_format() {
    let batch = Batch {
        width: 8,
        height: 8,
        commands: vec![
            Command::TexStorage2D {
                unit: 0,
                target: 0x0de1,
                levels: 3,
                internalformat: 0x8058,
                width: 8,
                height: 8,
            },
            Command::BindFramebufferTarget {
                target: 0x8ca8,
                id: 1,
            },
            Command::BlitFramebuffer {
                src: [0, 0, 8, 8],
                dst: [0, 0, 8, 8],
                mask: 0x4000,
                filter: 0x2600,
            },
            Command::TexImage3D {
                unit: 0,
                target: 0x806f,
                level: 0,
                internalformat: 0x8058,
                width: 2,
                height: 2,
                depth: 2,
                format: 0x1908,
                kind: 0x1401,
                data: Some(vec![0xab; 2 * 2 * 2 * 4]),
            },
            Command::CreateQuery(1),
            Command::BeginQuery {
                target: 0x8c2f,
                id: 1,
            },
            Command::EndQuery(0x8c2f),
            Command::GetQueryParameter {
                id: 1,
                pname: 0x8867,
            },
            Command::DeleteQuery(1),
        ],
    };
    let encoded = batch.encode().expect("encode extended WebGL2 batch");
    let decoded = Batch::decode(&encoded).expect("decode extended WebGL2 batch");
    assert_eq!(decoded, batch);
}
