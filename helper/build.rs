use std::{env, fs, path::Path};

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> usize {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize
}

fn add_resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    const HEADER: u32 = 32;
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(HEADER.to_le_bytes());
    for v in [0xffff, kind, 0xffff, id, 0, 0, 0x1010, 0, 0, 0, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn icon_resources(ico: &[u8]) -> Vec<u8> {
    const ICON: u16 = 3;
    const ICON_GROUP: u16 = 14;
    let mut out = Vec::new();
    add_resource(&mut out, 0, 0, &[]);
    let mut group = ico[..6].to_vec();
    for i in 0..u16_at(ico, 4) {
        let entry = &ico[6 + 16 * usize::from(i)..][..16];
        let image = &ico[u32_at(entry, 12)..][..u32_at(entry, 8)];
        add_resource(&mut out, ICON, i + 1, image);
        group.extend(&entry[..12]);
        group.extend((i + 1).to_le_bytes());
    }
    add_resource(&mut out, ICON_GROUP, 1, &group);
    out
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let resources = Path::new(&env::var("OUT_DIR").unwrap()).join("icon.res");
    fs::write(
        &resources,
        icon_resources(&fs::read("assets/icon.ico").unwrap()),
    )
    .unwrap();
    println!(
        "cargo:rustc-link-arg-bin=SteamRustHelper={}",
        resources.display()
    );
    for arg in [
        "/MANIFEST:EMBED",
        "/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'",
    ] {
        println!("cargo:rustc-link-arg-bins={arg}");
    }
}
