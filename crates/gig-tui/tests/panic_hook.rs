// The dashboard's panic hook, alone in its binary: it is process-wide.

use gig_tui::terminal::{install_panic_hook, take_worker_panic, WORKER_THREAD};

#[test]
fn a_worker_panic_is_recorded_as_its_message() {
    install_panic_hook();
    let _ = take_worker_panic();
    let worker = std::thread::Builder::new()
        .name(WORKER_THREAD.into())
        .spawn(|| panic!("uploader bug"))
        .unwrap();
    assert!(worker.join().is_err());
    assert_eq!(take_worker_panic().as_deref(), Some("uploader bug"));
}
