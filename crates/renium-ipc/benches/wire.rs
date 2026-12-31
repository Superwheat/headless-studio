//! Codec cost only: encode into and decode from a reused buffer, no transport.
use renium_ipc::{Edit, Frame, Instance, Message, Property, Surface, Value, decode, encode};
use std::{hint::black_box, time::Instant};

const N: u32 = 1_000_000;

fn measure(name: &str, message: Message<'_>) {
    let frame = Frame {
        request: 42,
        document: 1,
        revision: 512,
        message,
    };
    let mut buffer = [0; 512];
    let start = Instant::now();
    for _ in 0..N {
        black_box(encode(black_box(&frame), black_box(&mut buffer)).unwrap());
    }
    let enc = start.elapsed() / N;
    let bytes = encode(&frame, &mut buffer).unwrap();
    let start = Instant::now();
    for _ in 0..N {
        black_box(decode(black_box(bytes)).unwrap().unwrap());
    }
    let dec = start.elapsed() / N;
    assert_eq!(decode(bytes).unwrap().unwrap(), (frame, bytes.len()));
    println!(
        "{name:<24} {:>4} bytes  encode {:>4} ns/op  decode {:>4} ns/op",
        bytes.len(),
        enc.as_nanos(),
        dec.as_nanos()
    );
}

fn main() {
    println!("{N} iterations per direction");
    measure(
        "SetCamera",
        Message::SetCamera {
            timestamp_ns: 9_876_543_210,
            transform: [1.0; 12],
            vertical_fov: 70.0,
            focus_position: [0.; 3],
        },
    );
    measure(
        "RequestFrame",
        Message::RequestFrame {
            width: 1920,
            height: 1080,
            scale: 1.,
        },
    );
    measure(
        "FrameReady",
        Message::FrameReady {
            sequence: 32100,
            surface: Surface {
                generation: 1,
                receiver_handle: None,
                adapter_luid: 123456,
                width: 1920,
                height: 1080,
                dxgi_format: 87,
                acquire_key: 1,
                release_key: 0,
            },
        },
    );
    measure(
        "OpenDocument",
        Message::OpenDocument {
            path: r"C:\places\big.rbxl",
        },
    );
    let changes: [_; 8] = std::array::from_fn(|i| Property {
        id: i as u64 + 1,
        name: "Position",
        value: Value::Vector3([1.0, 2.0, 3.0]),
    });
    measure(
        "PropertiesChanged x8",
        Message::PropertiesChanged(changes.as_slice().into()),
    );
    let parts: [_; 8] = std::array::from_fn(|i| Instance {
        id: i as u64 + 100,
        parent: 1,
        index: i as u32,
        class: "Part",
        has_children: false,
        name: "Part",
    });
    measure(
        "InstancesAdded x8",
        Message::InstancesAdded(parts.as_slice().into()),
    );
    let edits: [_; 8] = std::array::from_fn(|i| {
        Edit::Set(Property {
            id: i as u64 + 1,
            name: "CFrame",
            value: Value::CFrame([0.5; 12]),
        })
    });
    measure(
        "ApplyTransaction x8",
        Message::ApplyTransaction {
            label: "Move",
            edits: edits.as_slice().into(),
        },
    );
}
