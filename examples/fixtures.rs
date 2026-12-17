//! Generate a private, reproducible mixed library; never write into an existing tree.
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
};
fn main() -> io::Result<()> {
    let root = PathBuf::from(std::env::args_os().nth(1).expect("new output directory"));
    fs::create_dir(&root)?;
    let samples = PathBuf::from("target/fixtures");
    let formats = [
        "pattern.png",
        "pattern.jpg",
        "pattern.webp",
        "pattern.gif",
        "pattern.bmp",
        "pattern.tga",
        "pattern.tiff",
        "tone.mp3",
        "tone.ogg",
        "tone.flac",
    ];
    let bytes: Vec<_> = formats
        .iter()
        .map(|f| fs::read(samples.join(f)).unwrap())
        .collect();
    let start = std::time::Instant::now();
    for group in 0..100 {
        let dir = root.join(format!("batch{group:03}"));
        fs::create_dir(&dir)?;
        for i in 0..1000 {
            let f = i % 10;
            let mut data = bytes[f].clone();
            // Trailing bytes distinguish some files for duplicate and hashing tests.
            if f == 0 && i % 20 == 0 {
                data.extend_from_slice(format!("{group}:{i}").as_bytes());
            }
            fs::write(dir.join(format!("asset-{i:04}-{}", formats[f])), &data)?;
        }
        if group % 10 == 9 {
            println!("{} files after {:?}", (group + 1) * 1000, start.elapsed());
        }
    }
    let mut f = fs::File::create(root.join("silence.wav"))?;
    let n: u32 = 32 * 60 * 8000 * 2;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + n).to_le_bytes())?;
    f.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x01\0")?;
    f.write_all(&8000u32.to_le_bytes())?;
    f.write_all(&16000u32.to_le_bytes())?;
    f.write_all(b"\x02\0\x10\0data")?;
    f.write_all(&n.to_le_bytes())?;
    f.set_len(n as u64 + 44)?;
    Ok(())
}
