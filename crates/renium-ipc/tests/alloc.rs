//! Heap traffic of the codec, counted per thread by a global allocator so harness
//! threads cannot disturb the count.
use renium_ipc::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

fn count() {
    // A const-initialized Cell needs no allocation or destructor registration.
    ALLOCATIONS.with(|n| n.set(n.get() + 1));
}

// SAFETY: forwards to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn allocations(f: impl FnOnce()) -> usize {
    let before = ALLOCATIONS.with(Cell::get);
    f();
    ALLOCATIONS.with(Cell::get) - before
}

#[test]
fn hot_paths_allocate_only_per_decoded_batch() {
    let frame = |message| Frame {
        request: 0,
        document: 1,
        revision: 9,
        message,
    };
    let changes: [_; 8] = std::array::from_fn(|_| Property {
        id: 7,
        name: "Position",
        value: Value::Vector3([1.0, 2.0, 3.0]),
    });
    let edits: [_; 4] = std::array::from_fn(|_| Edit::Move {
        id: 2,
        parent: 3,
        index: 4,
    });
    let camera = frame(Message::SetCamera {
        timestamp_ns: 1,
        transform: [0.5; 12],
        vertical_fov: 70.0,
        focus_position: [0.; 3],
    });
    let batch = frame(Message::PropertiesChanged(changes.as_slice().into()));
    let transaction = frame(Message::ApplyTransaction {
        label: "Move",
        edits: edits.as_slice().into(),
    });
    check("camera", &camera, 0);
    check("batch", &batch, 1);
    check("transaction", &transaction, 1);
}

fn check(name: &str, frame: &Frame<'_>, decode_allocations: usize) {
    let mut buf = [0; 512];
    let mut len = 0;
    assert_eq!(
        allocations(|| len = encode(frame, &mut buf).unwrap().len()),
        0,
        "{name} encode"
    );
    let mut decoded = None;
    let n = allocations(|| decoded = Some(decode(&buf[..len]).unwrap().unwrap()));
    assert_eq!(n, decode_allocations, "{name} decode");
    let (decoded, _) = decoded.unwrap();
    assert_eq!(&decoded, frame);
    // Strings in decoded batches still borrow the receive buffer.
    if let Message::PropertiesChanged(items) = &decoded.message {
        assert!(buf.as_ptr_range().contains(&items[0].name.as_ptr()));
    }
}
