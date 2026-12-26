//! El cliente Android (Java, sin bincode) arma estos paquetes a mano. Este test fija los bytes
//! esperados en `apps/android/tests/wire-fixtures.txt`, que también verifica `WireTest.java`.
//! Para regenerar: `UPDATE_ANDROID_FIXTURES=1 cargo test -p agentdesk-protocol --test android_wire`.

use agentdesk_protocol::*;
use uuid::Uuid;

fn samples() -> Vec<(&'static str, DataPacket)> {
    let job = Uuid::parse_str("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0").unwrap();
    let c = DataPacket::Control;
    vec![
        ("ping", c(ControlMessage::Ping { ts_ms: 1234567 })),
        ("select_monitor", c(ControlMessage::SelectMonitor { index: 2 })),
        ("clipboard", c(ControlMessage::ClipboardText { text: "hola ñ €".into() })),
        ("special", c(ControlMessage::SpecialKey { combo: "Ctrl+Alt+Del".into() })),
        ("session_action", c(ControlMessage::SessionAction { action: "fs2".into(), target_user: None, delay_secs: None })),
        (
            "session_action_json",
            c(ControlMessage::SessionAction { action: "winlogon-signin".into(), target_user: Some(r#"{"username":"ñandú"}"#.into()), delay_secs: None }),
        ),
        ("keyframe", c(ControlMessage::RequestKeyframe)),
        ("codec_auto", c(ControlMessage::VideoCodecPolicy { preference: VideoCodecPreference::Auto })),
        ("fs_drives", c(ControlMessage::FsRequest { req_id: 7, op: FsOp::Drives })),
        ("fs_list", c(ControlMessage::FsRequest { req_id: 8, op: FsOp::List { path: "C:\\Users".into() } })),
        (
            "fs_get",
            c(ControlMessage::FsRequest {
                req_id: 9,
                op: FsOp::Get { job, paths: vec!["C:\\a.txt".into()], dest: FsDest::Dir("Android".into()), conflict: FsConflict::Overwrite },
            }),
        ),
        (
            "fs_job_start",
            c(ControlMessage::FsJobStart { job, dest: FsDest::Dir("C:\\Users".into()), conflict: FsConflict::KeepBoth, total_bytes: 5, total_files: 1 }),
        ),
        ("fs_item", c(ControlMessage::FsItem { job, rel_path: "foto.jpg".into(), size: 5, is_dir: false, mtime_ms: 1700000000000 })),
        ("fs_data", c(ControlMessage::FsData { job, data: vec![1, 2, 3, 4, 5] })),
        ("fs_job_end", c(ControlMessage::FsJobEnd { job, ok: true, message: String::new() })),
        ("fs_job_result", c(ControlMessage::FsJobResult { job, ok: false, message: "Transferencia rechazada".into() })),
        (
            "monitor_list",
            c(ControlMessage::MonitorList {
                monitors: vec![
                    MonitorInfo { index: 0, name: "DISPLAY1".into(), width: 1920, height: 1080, is_primary: true },
                    MonitorInfo { index: 1, name: "DISPLAY2".into(), width: 1280, height: 1024, is_primary: false },
                ],
                active_index: 1,
            }),
        ),
        (
            "fs_listing",
            c(ControlMessage::FsResponse {
                req_id: 8,
                result: Ok(FsReply::Listing {
                    path: "C:\\Users".into(),
                    entries: vec![FsEntry { name: "juan".into(), is_dir: true, size: 0, mtime_ms: -1, hidden: false }],
                }),
            }),
        ),
        (
            "fs_drives_reply",
            c(ControlMessage::FsResponse {
                req_id: 7,
                result: Ok(FsReply::Drives {
                    drives: vec![FsDrive { path: "C:\\".into(), label: "Sistema".into(), total_bytes: 100, free_bytes: 40, kind: "fixed".into() }],
                    places: vec![],
                }),
            }),
        ),
        ("fs_error", c(ControlMessage::FsResponse { req_id: 3, result: Err("sin acceso".into()) })),
    ]
}

#[test]
fn android_wire_fixtures() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/android/tests/wire-fixtures.txt");
    let mut text = String::new();
    for (name, pkt) in samples() {
        let hex: String = pkt.encode().unwrap().iter().map(|b| format!("{b:02x}")).collect();
        text.push_str(&format!("{name} {hex}\n"));
    }
    if std::env::var_os("UPDATE_ANDROID_FIXTURES").is_some() {
        std::fs::write(path, &text).unwrap();
    }
    let on_disk = std::fs::read_to_string(path).expect("falta wire-fixtures.txt");
    assert_eq!(on_disk.replace("\r\n", "\n"), text, "los bytes del protocolo cambiaron: revisá Wire.java");
}
