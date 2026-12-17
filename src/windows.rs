use anyhow::{ensure, Result};
use image::RgbaImage;
use rodio::Decoder;
use std::ffi::c_void;
use std::{
    io::{BufReader, Cursor},
    os::windows::ffi::OsStrExt,
    path::Path,
};
extern "C" {
    fn mb_recycle(path: *const u16) -> i32;
    fn mb_image(
        path: *const u16,
        data: *mut c_void,
        alloc: unsafe extern "C" fn(*mut c_void, u32, u32) -> *mut u8,
    ) -> i32;
    fn mb_audio(
        path: *const u16,
        data: *mut c_void,
        append: unsafe extern "C" fn(*mut c_void, *const u8, u32) -> i32,
        ch: *mut u32,
        hz: *mut u32,
    ) -> i32;
}
fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}
pub fn recycle(p: &Path) -> Result<()> {
    ensure!(
        p.is_absolute() && p.symlink_metadata()?.is_file(),
        "只支持普通文件"
    );
    let hr = unsafe { mb_recycle(wide(p).as_ptr()) };
    ensure!(
        hr == 0 && !p.try_exists()?,
        "无法移入回收站 ({hr:#X})，请检查文件占用、权限和回收站设置"
    );
    Ok(())
}

pub fn image(p: &Path) -> Result<RgbaImage> {
    unsafe extern "C" fn alloc(dest: *mut c_void, w: u32, h: u32) -> *mut u8 {
        let dest = dest.cast::<RgbaImage>();
        *dest = RgbaImage::new(w, h);
        (&mut *dest).as_mut_ptr()
    }
    let mut out = RgbaImage::default();
    let hr = unsafe { mb_image(wide(p).as_ptr(), std::ptr::addr_of_mut!(out).cast(), alloc) };
    ensure!(
        hr >= 0,
        "Windows 图片解码失败 ({hr:#X})，请检查 AV1 图像扩展"
    );
    Ok(out)
}
pub fn audio(p: &Path) -> Result<Decoder<BufReader<Cursor<Vec<u8>>>>> {
    unsafe extern "C" fn append(dest: *mut c_void, src: *const u8, n: u32) -> i32 {
        let dest = dest.cast::<Vec<u8>>();
        if (*dest).len() + n as usize > 384 * 1024 * 1024 {
            return 0;
        }
        if n > 0 {
            (*dest).extend_from_slice(std::slice::from_raw_parts(src, n as usize))
        }
        1
    }
    let mut buf = vec![0u8; 44];
    let (mut ch, mut hz) = (0, 0);
    let hr = unsafe {
        mb_audio(
            wide(p).as_ptr(),
            std::ptr::addr_of_mut!(buf).cast(),
            append,
            &mut ch,
            &mut hz,
        )
    };
    ensure!(
        hr >= 0 && buf.len() > 44 && ch > 0 && ch <= 32 && hz > 0 && hz < 1000000,
        "Windows 音频解码失败 ({hr:#X})"
    );
    let len = buf.len() as u32;
    buf[..44].copy_from_slice(b"RIFF____WAVEfmt \x10\0\0\0\x01\0____________\x10\0data____");
    for (offset, val) in [(4, len - 8), (24, hz), (28, hz * ch * 2), (40, len - 44)] {
        buf[offset..offset + 4].copy_from_slice(&val.to_le_bytes())
    }
    buf[22..24].copy_from_slice(&(ch as u16).to_le_bytes());
    buf[32..34].copy_from_slice(&((ch * 2) as u16).to_le_bytes());
    Ok(Decoder::new(BufReader::new(Cursor::new(buf)))?)
}
