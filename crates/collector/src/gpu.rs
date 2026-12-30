// SPDX-License-Identifier: GPL-3.0-or-later

//! GPU VRAM counters read from sysfs.

use std::fs;
use std::path::Path;

use crate::host::read_system;
use crate::model::GpuMemory;

/// Default location of the DRM class directory.
pub const DEFAULT_SYSFS_DRM: &str = "/sys/class/drm";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sensors {
    pub celsius: Option<i64>,
    pub watts: Option<u64>,
}

pub fn sensors(root: &Path, card: &str) -> Sensors {
    if card_index(card).is_none() {
        return Sensors::default();
    }
    let device = root.join(card).join("device");
    let mut out = Sensors::default();
    if let Ok(entries) = fs::read_dir(device.join("hwmon")) {
        for entry in entries.flatten() {
            let path = entry.path();
            let read = |field: &str| {
                fs::read_to_string(path.join(field))
                    .ok()
                    .and_then(|v| v.trim().parse::<i64>().ok())
            };
            if fs::read_to_string(path.join("temp1_label")).is_ok_and(|v| v.trim() == "edge") {
                out.celsius = read("temp1_input")
                    .filter(|v| (-40000..=150000).contains(v))
                    .map(|v| v / 1000);
            }
            if let Some(power) = read("power1_average")
                .or_else(|| read("power1_input"))
                .filter(|v| (0..=2_000_000_000).contains(v))
            {
                out.watts = Some((power as u64 + 500000) / 1000000);
            }
        }
    }
    out
}

// Several AMD models share a PCI ID. Only a matching revision identifies
// a specific variant. Cache names, not the complete system databases.
#[derive(Debug, Default)]
pub(crate) struct Names(std::collections::BTreeMap<(String, Option<u8>), Option<String>>);

impl Names {
    pub(crate) fn resolve(&mut self, root: &Path, cards: &mut [GpuMemory]) {
        for card in cards.iter_mut() {
            let Some(pci) = card.pci_id.as_deref() else {
                continue;
            };
            let revision = fs::read_to_string(root.join(&card.card).join("device/revision"))
                .ok()
                .and_then(|v| u8::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok());
            card.display_name = self
                .0
                .entry((pci.to_owned(), revision))
                .or_insert_with(|| {
                    let (vendor, device) = pci.split_once(':')?;
                    if vendor == "1002"
                        && let Some(rev) = revision
                        && let Some(db) = read_system("/usr/share/libdrm/amdgpu.ids")
                        && let Some(name) = amd_name(&db, device, rev)
                    {
                        return Some(name.to_string());
                    }
                    let db = [
                        "/usr/share/hwdata/pci.ids",
                        "/usr/share/misc/pci.ids",
                        "/usr/share/pci.ids",
                    ]
                    .into_iter()
                    .find_map(read_system)?;
                    pci_name(&db, vendor, device).map(str::to_owned)
                })
                .clone();
        }
        // Keep identical boards distinguishable even with only one visible.
        let names: Vec<_> = cards.iter().map(|g| g.label().to_string()).collect();
        for (i, card) in cards.iter_mut().enumerate() {
            if names.iter().filter(|n| **n == names[i]).count() > 1 {
                card.display_name = Some(format!("{} #{}", names[i], i + 1));
            }
        }
    }
}

fn amd_name<'a>(db: &'a str, device: &str, revision: u8) -> Option<&'a str> {
    db.lines().find_map(|line| {
        let mut fields = line.splitn(3, ',').map(str::trim);
        if !fields.next()?.eq_ignore_ascii_case(device)
            || u8::from_str_radix(fields.next()?, 16).ok()? != revision
        {
            return None;
        }
        fields.next().filter(|name| !name.is_empty())
    })
}

fn pci_name<'a>(db: &'a str, vendor: &str, device: &str) -> Option<&'a str> {
    let mut group = false;
    for line in db.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if !line.starts_with('\t') {
            group = line.split_whitespace().next() == Some(vendor);
        } else if group && !line.starts_with("\t\t") {
            let Some((id, raw)) = line.trim_start().split_once(' ') else {
                continue;
            };
            if id != device {
                continue;
            }
            let raw = raw.trim();
            let name = raw
                .split_once('[')
                .and_then(|(_, s)| s.split_once(']'))
                .map_or(raw, |(model, _)| model);
            // Never guess a model from a list of possible variants.
            let name = if name.contains('/') {
                raw.split('[').next()?.trim()
            } else {
                name
            };
            return (!name.is_empty()).then_some(name);
        }
    }
    None
}

/// Reads VRAM counters of every GPU found under `sysfs_drm`.
///
/// Entries named `card<N>` are inspected (symbolic links are followed). Cards
/// that do not expose readable `mem_info_vram_{used,total}` files are skipped.
/// The result is sorted by card number. An unreadable directory yields an
/// empty list.
pub fn read_gpus(sysfs_drm: &Path) -> Vec<GpuMemory> {
    let Ok(entries) = fs::read_dir(sysfs_drm) else {
        return Vec::new();
    };
    let mut cards: Vec<(u64, GpuMemory)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let index = card_index(&name)?;
            let gpu = read_card(&entry.path(), name)?;
            Some((index, gpu))
        })
        .collect();
    cards.sort_by_key(|(index, _)| *index);
    cards.into_iter().map(|(_, gpu)| gpu).collect()
}

/// Returns `N` for names of the exact form `card<N>` (one or more digits).
fn card_index(name: &str) -> Option<u64> {
    let digits = name.strip_prefix("card")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Reads one card directory. `None` if the VRAM counters are unusable.
fn read_card(card_dir: &Path, card: String) -> Option<GpuMemory> {
    let device = card_dir.join("device");
    let vram_used_bytes = read_u64(&device.join("mem_info_vram_used"))?;
    let vram_total_bytes = read_u64(&device.join("mem_info_vram_total"))?;
    let busy_percent = read_u64(&device.join("gpu_busy_percent"))
        .filter(|v| *v <= 100)
        .map(|v| v as u8);
    let uevent = fs::read_to_string(device.join("uevent")).unwrap_or_default();
    Some(GpuMemory {
        card,
        driver: uevent_value(&uevent, "DRIVER"),
        display_name: None,
        pci_id: uevent_value(&uevent, "PCI_ID").map(|s| s.to_lowercase()),
        vram_used_bytes,
        vram_total_bytes,
        busy_percent,
    })
}

/// Reads a file holding a single decimal integer.
fn read_u64(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Finds the value of `KEY=value` in uevent content. Empty values give `None`.
fn uevent_value(uevent: &str, key: &str) -> Option<String> {
    uevent.lines().find_map(|line| {
        let value = line.trim().strip_prefix(key)?.strip_prefix('=')?.trim();
        (!value.is_empty()).then(|| value.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revision_distinguishes_variants() {
        let db = "7550, C0, AMD Radeon RX 9070 XT\n7550, C3, AMD Radeon RX 9070";
        assert_eq!(amd_name(db, "7550", 0xc0), Some("AMD Radeon RX 9070 XT"));
        assert_eq!(amd_name(db, "7550", 0xc3), Some("AMD Radeon RX 9070"));
        assert_eq!(amd_name(db, "7550", 0xc2), None);
    }

    #[test]
    fn pci_fallback_respects_vendor_and_ambiguity() {
        let db = "1002  AMD\n\t13c0  Granite Ridge [Radeon 610M]\n\t7550  Navi 48 [Radeon RX 9070/9070 XT]\n10de  NVIDIA\n\t13c0  GM204 [GeForce GTX 980]";
        assert_eq!(pci_name(db, "1002", "13c0"), Some("Radeon 610M"));
        assert_eq!(pci_name(db, "1002", "7550"), Some("Navi 48"));
        assert_eq!(pci_name(db, "10de", "13c0"), Some("GeForce GTX 980"));
        assert_eq!(pci_name(db, "8086", "13c0"), None);
    }

    #[test]
    fn sensors_follow_card_and_ignore_missing_or_bad_values() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("card2/device/hwmon/hwmon8");
        fs::create_dir_all(&base).unwrap();
        for (field, v) in [
            ("temp1_label", "edge\n"),
            ("temp1_input", "54721"),
            ("power1_average", "78400000"),
            ("power1_input", "122000000"),
        ] {
            fs::write(base.join(field), v).unwrap();
        }
        let s = sensors(dir.path(), "card2");
        assert_eq!((s.celsius, s.watts), (Some(54), Some(78)));
        assert_eq!(sensors(dir.path(), "card1"), Sensors::default());
        fs::write(base.join("temp1_input"), "bad").unwrap();
        fs::remove_file(base.join("power1_average")).unwrap();
        let s = sensors(dir.path(), "card2");
        assert_eq!((s.celsius, s.watts), (None, Some(122)));
    }
    #[test]
    fn card_index_accepts_only_card_digits() {
        assert_eq!(card_index("card0"), Some(0));
        assert_eq!(card_index("card12"), Some(12));
        assert_eq!(card_index("card"), None);
        assert_eq!(card_index("card1-DP-1"), None);
        assert_eq!(card_index("renderD128"), None);
        assert_eq!(card_index("version"), None);
        assert_eq!(card_index("card1a"), None);
    }

    #[test]
    fn uevent_value_extracts_keys() {
        let text = "DRIVER=amdgpu\nPCI_ID=1002:7550\nPCI_SLOT_NAME=0000:03:00.0\n";
        assert_eq!(uevent_value(text, "DRIVER").as_deref(), Some("amdgpu"));
        assert_eq!(uevent_value(text, "PCI_ID").as_deref(), Some("1002:7550"));
        assert_eq!(uevent_value(text, "PCI"), None);
        assert_eq!(uevent_value("DRIVER=\n", "DRIVER"), None);
    }
}
