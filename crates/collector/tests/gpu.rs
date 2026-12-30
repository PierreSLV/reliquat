// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::{Path, PathBuf};

use collector::gpu::read_gpus;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(rel)
}

/// Temporary directory removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("collector-gpu-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_card_device(device: &Path, used: &str, total: &str, busy: Option<&str>) {
    fs::create_dir_all(device).unwrap();
    fs::write(device.join("mem_info_vram_used"), used).unwrap();
    fs::write(device.join("mem_info_vram_total"), total).unwrap();
    if let Some(b) = busy {
        fs::write(device.join("gpu_busy_percent"), b).unwrap();
    }
}

#[test]
fn fixture_drm_returns_two_cards() {
    let gpus = read_gpus(&fixture("sysfs/drm"));
    assert_eq!(gpus.len(), 2);

    let c1 = &gpus[0];
    assert_eq!(c1.card, "card1");
    assert_eq!(c1.vram_used_bytes, 4294967296);
    assert_eq!(c1.vram_total_bytes, 17179869184);
    assert_eq!(c1.busy_percent, Some(37));
    assert_eq!(c1.driver.as_deref(), Some("amdgpu"));
    assert_eq!(c1.pci_id.as_deref(), Some("1002:7550"));

    let c2 = &gpus[1];
    assert_eq!(c2.card, "card2");
    assert_eq!(c2.vram_used_bytes, 0);
    assert_eq!(c2.vram_total_bytes, 8589934592);
    assert_eq!(c2.busy_percent, None);
    assert_eq!(c2.driver, None);
    assert_eq!(c2.pci_id, None);
}

#[test]
fn empty_drm_returns_nothing() {
    assert!(read_gpus(&fixture("sysfs/empty")).is_empty());
}

#[test]
fn missing_path_returns_nothing() {
    assert!(read_gpus(&fixture("sysfs/does-not-exist")).is_empty());
}

#[test]
fn numeric_sort_and_symlinks_are_followed() {
    let tmp = TempDir::new("symlink");
    let drm = tmp.0.join("drm");
    let elsewhere = tmp.0.join("elsewhere/real_card");
    fs::create_dir_all(&drm).unwrap();

    // card10 is a real directory, card2 is a symlink to a directory elsewhere.
    write_card_device(&drm.join("card10/device"), "10", "100", None);
    write_card_device(&elsewhere.join("device"), "2", "200", None);
    std::os::unix::fs::symlink(&elsewhere, drm.join("card2")).unwrap();

    let gpus = read_gpus(&drm);
    let names: Vec<_> = gpus.iter().map(|g| g.card.as_str()).collect();
    assert_eq!(names, ["card2", "card10"]);
    assert_eq!(gpus[0].vram_used_bytes, 2);
    assert_eq!(gpus[0].vram_total_bytes, 200);
}

#[test]
fn busy_percent_above_100_is_none() {
    let tmp = TempDir::new("busy");
    let drm = tmp.0.join("drm");
    write_card_device(&drm.join("card0/device"), "1\n", " 2 \n", Some("101\n"));
    write_card_device(&drm.join("card1/device"), "1", "2", Some("100"));

    let gpus = read_gpus(&drm);
    assert_eq!(gpus.len(), 2);
    assert_eq!(gpus[0].busy_percent, None);
    assert_eq!(gpus[0].vram_total_bytes, 2);
    assert_eq!(gpus[1].busy_percent, Some(100));
}
