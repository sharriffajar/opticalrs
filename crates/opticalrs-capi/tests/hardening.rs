use std::ffi::CStr;
use std::ptr;

use bluray::*;
use opticalrs_core::{parse_clpi, parse_dvd_ifo, parse_iso, parse_mpls, M2tsIter, VobIter};

#[derive(Clone)]
struct XorShift64(u64);

impl XorShift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn fill(&mut self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(8) {
            let v = self.next_u64().to_le_bytes();
            for (dst, src) in chunk.iter_mut().zip(v.iter()) {
                *dst = *src;
            }
        }
    }
}

#[test]
fn capi_null_safety_and_lifecycle() {
    let mut maj = 0;
    let mut min = 0;
    let mut mic = 0;
    bd_get_version(&mut maj, &mut min, &mut mic);
    assert_eq!((maj, min, mic), (1, 3, 4));

    assert!(bd_open(ptr::null(), ptr::null()).is_null());
    assert_eq!(bd_get_titles(ptr::null_mut(), 0, 0), 0);
    assert_eq!(bd_get_main_title(ptr::null_mut()), -1);
    assert!(bd_get_title_info(ptr::null_mut(), 0, 0).is_null());
    assert_eq!(bd_select_title(ptr::null_mut(), 0), 0);
    assert_eq!(bd_seek(ptr::null_mut(), 100), -1);
    assert_eq!(bd_seek_time(ptr::null_mut(), 45000), -1);
    assert_eq!(bd_seek_chapter(ptr::null_mut(), 0), -1);
    assert_eq!(bd_read(ptr::null_mut(), ptr::null_mut(), 16), -1);
    assert_eq!(bd_tell(ptr::null_mut()), -1);
    assert_eq!(bd_tell_time(ptr::null_mut()), 0);
    assert_eq!(bd_get_title_size(ptr::null_mut()), 0);
    assert!(bd_get_disc_info(ptr::null_mut()).is_null());

    let ev_name = bd_event_name(4);
    assert!(!ev_name.is_null());
    let name = unsafe { CStr::from_ptr(ev_name) }.to_str().unwrap();
    assert_eq!(name, "ANGLE");
    let ev_title = unsafe { CStr::from_ptr(bd_event_name(5)) }
        .to_str()
        .unwrap();
    assert_eq!(ev_title, "TITLE");

    let bd = bd_init();
    assert!(!bd.is_null());
    assert_eq!(bd_psr_write(bd, 10, 42), 0);
    assert_eq!(bd_psr_read(bd, 10), 42);
    assert_eq!(bd_psr_read(bd, -1), 0);
    assert_eq!(bd_gpr_write(bd, 5, 999), 0);
    assert_eq!(bd_gpr_read(bd, 5), 999);
    assert_eq!(bd_gpr_write(bd, 99999, 1), -1);
    bd_set_debug_mask(0x00FF);
    assert_eq!(bd_get_debug_mask(), 0x00FF);
    assert_eq!(bd_set_rate(bd, 2), 1);
    bd_set_scr(bd, 90_000);
    bd_close(bd);
    bd_close(ptr::null_mut());
}

#[test]
fn fuzz_10000_malformed_inputs_zero_panics() {
    let mut rng = XorShift64(0xDEAD_BEEF_CAFE_BABE);
    let mut buf = vec![0u8; 4096];

    for i in 0..10_000usize {
        let len = (rng.next_u64() as usize) % 2048;
        let slice = &mut buf[..len];
        rng.fill(slice);

        // Bias some cases with valid headers to exercise deeper parser branches.
        match i % 5 {
            0 => {
                if slice.len() >= 8 {
                    slice[..8].copy_from_slice(b"MPLS0200");
                }
                let _ = parse_mpls(slice);
            }
            1 => {
                if slice.len() >= 8 {
                    slice[..8].copy_from_slice(b"HDMV0200");
                }
                let _ = parse_clpi(slice);
            }
            2 => {
                if slice.len() >= 12 {
                    if i % 2 == 0 {
                        slice[..12].copy_from_slice(b"DVDVIDEO-VMG");
                    } else {
                        slice[..12].copy_from_slice(b"DVDVIDEO-VTS");
                    }
                }
                let _ = parse_dvd_ifo(slice);
                let _ = VobIter::new(slice).count();
            }
            3 => {
                if slice.len() >= 192 {
                    slice[4] = 0x47;
                }
                let _ = M2tsIter::new(slice).count();
            }
            _ => {
                let _ = parse_iso(slice);
            }
        }
    }
}
