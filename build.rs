//! Embeds the icon, version info and manifest into the .exe.

#[path = "src/ui/icon_art.rs"]
mod icon_art;

use std::io::Write;

const MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
  </application></compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
  </windowsSettings></application>
</assembly>"#;

/// 32-bit BMP-style .ico with several sizes.
fn ico() -> Vec<u8> {
    let sizes = [16u32, 24, 32, 48, 64, 128];
    let images: Vec<Vec<u8>> = sizes
        .iter()
        .map(|&n| {
            let rgba = icon_art::render(n);
            let mut b = Vec::new();
            for v in [40, n, n * 2, 1 | (32 << 16), 0, 0, 0, 0, 0, 0] {
                b.extend(v.to_le_bytes());
            }
            for y in (0..n).rev() {
                for x in 0..n {
                    let i = ((y * n + x) * 4) as usize;
                    b.extend([rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
                }
            }
            b.resize(b.len() + (n.div_ceil(32) * 4 * n) as usize, 0);
            b
        })
        .collect();
    let mut out = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (n, img) in sizes.iter().zip(&images) {
        out.extend([*n as u8, *n as u8, 0, 0, 1, 0, 32, 0]);
        out.extend((img.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += img.len() as u32;
    }
    out.extend(images.concat());
    out
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/ui/icon_art.rs");
    let path = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("app.ico");
    std::fs::File::create(&path).and_then(|mut f| f.write_all(&ico())).expect("write icon");
    winresource::WindowsResource::new()
        .set_icon(&path.to_string_lossy())
        .set("ProductName", "WinForge")
        .set("FileDescription", "WinForge - Windows setup and tuning")
        .set_manifest(MANIFEST)
        .compile()
        .expect("embed Windows resources");
}
