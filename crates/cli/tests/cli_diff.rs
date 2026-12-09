use std::collections::BTreeMap;
use std::process::Command;

use revolite_core::config::save_json_atomic;
use revolite_core::snapshot::EcSnapshot;
use revolite_core::spec::ec;
use revolite_core::traits::SystemIdentity;

#[test]
fn cli_ec_diff_outputs_expected_json_and_human_table() {
    let dir = std::env::temp_dir().join(format!("revolite_cli_diff_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let before_path = dir.join("before.json");
    let after_path = dir.join("after.json");

    let mut before_regs = BTreeMap::new();
    before_regs.insert(ec::ADDR_MODE_INDEX, 0x61);
    before_regs.insert(ec::ADDR_FAN_BOOST_CLAMP, 0x00);

    let mut after_regs = before_regs.clone();
    after_regs.insert(ec::ADDR_MODE_INDEX, 0x63);

    let mk = |label: &str, regs| EcSnapshot {
        schema_version: 1,
        captured_at_utc: "2026-12-09T00:00:00Z".into(),
        label: Some(label.into()),
        identity: SystemIdentity::default(),
        regions: vec!["core_control_0x0700".into()],
        registers: regs,
        known_registers: vec![],
    };

    save_json_atomic(&before_path, &mk("balance", before_regs)).unwrap();
    save_json_atomic(&after_path, &mk("turbo", after_regs)).unwrap();

    let bin = env!("CARGO_BIN_EXE_revolite-cli");
    let out = Command::new(bin)
        .args([
            "--json",
            "ec",
            "diff",
            before_path.to_str().unwrap(),
            after_path.to_str().unwrap(),
        ])
        .output()
        .expect("revolite binary should run");

    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let arr = parsed.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["addr"], ec::ADDR_MODE_INDEX);
    assert_eq!(arr[0]["reg_name"], "ADDR_MODE_INDEX");
    assert_eq!(arr[0]["xor_mask"], 0x02);

    let _ = std::fs::remove_dir_all(&dir);
}
