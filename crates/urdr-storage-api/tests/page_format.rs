//! Tests for the page header, checksums and file header (format version 1).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use proptest::prelude::*;
use urdr_storage_api::{
    ChecksumAlgorithm, FORMAT_MAJOR_VERSION, Features, FileHeader, Lsn, PAGE_ALIGN,
    PAGE_HEADER_SIZE, PAGE_PAYLOAD_SIZE, PAGE_SIZE, PageBuf, PageId, PageType, StorageError,
};

const ALGO: ChecksumAlgorithm = ChecksumAlgorithm::Crc32c;

fn page_types() -> impl Strategy<Value = PageType> {
    prop_oneof![
        Just(PageType::FileHeader),
        Just(PageType::Free),
        Just(PageType::FreeList),
        Just(PageType::BTreeInner),
        Just(PageType::BTreeLeaf),
        Just(PageType::Overflow),
        Just(PageType::Undo),
        Just(PageType::TxnStatus),
    ]
}

fn sealed(id: u64, ty: PageType, lsn: u64, fill: u8) -> PageBuf {
    let mut page = PageBuf::new(ty);
    page.set_lsn(Lsn(lsn));
    page.payload_mut().fill(fill);
    page.seal(PageId(id), ALGO);
    page
}

/// Rewrites the checksum after a test edits header bytes directly.
fn reseal_raw(page: &mut PageBuf) {
    let sum = ALGO.checksum(&page.as_bytes()[4..]);
    page.as_bytes_mut()[0..4].copy_from_slice(&sum.to_le_bytes());
}

#[test]
fn layout_constants() {
    assert_eq!(PAGE_SIZE, 8192);
    assert_eq!(PAGE_HEADER_SIZE, 32);
    assert_eq!(PAGE_PAYLOAD_SIZE, 8160);
    assert_eq!(FORMAT_MAJOR_VERSION, 1);
    let page = PageBuf::zeroed();
    assert_eq!(page.as_bytes().as_ptr() as usize % PAGE_ALIGN, 0);
}

/// Golden bytes: the header layout must not change without a format version
/// bump (invariant 3).
#[test]
fn header_layout_is_stable() {
    let page = sealed(
        0x0102_0304_0506_0708,
        PageType::BTreeLeaf,
        0x1112_1314_1516_1718,
        0xAB,
    );
    let b = page.as_bytes();
    assert_eq!(&b[4..6], &[1, 0], "format version");
    assert_eq!(b[6], 5, "page type");
    assert_eq!(b[7], 0, "flags");
    assert_eq!(&b[8..16], &[8, 7, 6, 5, 4, 3, 2, 1], "page id");
    assert_eq!(
        &b[16..24],
        &[0x18, 0x17, 0x16, 0x15, 0x14, 0x13, 0x12, 0x11],
        "lsn"
    );
    assert_eq!(&b[24..32], &[0; 8], "reserved");
    assert!(b[32..].iter().all(|&x| x == 0xAB));
    let crc = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    assert_eq!(
        crc,
        crc32c_reference(&b[4..]),
        "checksum is CRC-32C of bytes 4.."
    );
}

/// Bitwise CRC-32C (Castagnoli, reflected, init and xorout 0xFFFFFFFF),
/// independent of the `crc32c` crate.
fn crc32c_reference(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0x82F6_3B78 & mask);
        }
    }
    !crc
}

#[test]
fn crc32c_check_value() {
    // The standard check value for CRC-32C.
    assert_eq!(ALGO.checksum(b"123456789"), 0xE306_9283);
    assert_eq!(crc32c_reference(b"123456789"), 0xE306_9283);
}

#[test]
fn zeroed_page_fails_verification() {
    let page = PageBuf::zeroed();
    assert!(matches!(
        page.verify(PageId(1), ALGO),
        Err(StorageError::ChecksumMismatch { .. })
    ));
}

#[test]
fn misdirected_page_is_detected() {
    let page = sealed(7, PageType::BTreeLeaf, 1, 0);
    match page.verify(PageId(8), ALGO) {
        Err(StorageError::MisdirectedPage { expected, found }) => {
            assert_eq!(expected, PageId(8));
            assert_eq!(found, PageId(7));
        }
        other => panic!("expected MisdirectedPage, got {other:?}"),
    }
}

#[test]
fn other_format_version_is_refused() {
    let mut page = sealed(3, PageType::Overflow, 0, 1);
    page.as_bytes_mut()[4..6].copy_from_slice(&2u16.to_le_bytes());
    reseal_raw(&mut page);
    assert!(matches!(
        page.verify(PageId(3), ALGO),
        Err(StorageError::UnsupportedFormatVersion {
            found: 2,
            supported: 1
        })
    ));
}

#[test]
fn reserved_bits_are_refused() {
    for offset in [7usize, 24, 31] {
        let mut page = sealed(3, PageType::Overflow, 0, 1);
        page.as_bytes_mut()[offset] = 1;
        reseal_raw(&mut page);
        assert!(
            matches!(
                page.verify(PageId(3), ALGO),
                Err(StorageError::ReservedBitsSet(_))
            ),
            "offset {offset}"
        );
    }
}

#[test]
fn unknown_page_type_is_refused() {
    for ty in [0u8, 9, 255] {
        let mut page = sealed(3, PageType::Overflow, 0, 1);
        page.as_bytes_mut()[6] = ty;
        reseal_raw(&mut page);
        assert!(matches!(
            page.verify(PageId(3), ALGO),
            Err(StorageError::UnknownPageType(t)) if t == ty
        ));
    }
}

#[test]
fn seal_clears_stale_header_fields() {
    let mut page = PageBuf::new(PageType::Free);
    page.as_bytes_mut()[7] = 0xFF;
    page.as_bytes_mut()[24..32].fill(0xFF);
    page.seal(PageId(2), ALGO);
    assert!(page.verify(PageId(2), ALGO).is_ok());
}

proptest! {
    #[test]
    fn seal_then_verify_round_trips(
        id in any::<u64>(),
        ty in page_types(),
        lsn in any::<u64>(),
        payload in proptest::collection::vec(any::<u8>(), PAGE_PAYLOAD_SIZE),
    ) {
        let mut page = PageBuf::new(ty);
        page.set_lsn(Lsn(lsn));
        page.payload_mut().copy_from_slice(&payload);
        page.seal(PageId(id), ALGO);
        let header = page.verify(PageId(id), ALGO).unwrap();
        prop_assert_eq!(header.page_type, ty);
        prop_assert_eq!(header.page_id, PageId(id));
        prop_assert_eq!(header.lsn, Lsn(lsn));
        prop_assert_eq!(page.payload(), &payload[..]);
    }

    /// CRC-32C detects every single-bit error, so no flipped bit anywhere in
    /// the page (header or payload) may pass verification.
    #[test]
    fn any_bit_flip_is_detected(
        fill in any::<u8>(),
        bit in 0usize..PAGE_SIZE * 8,
    ) {
        let mut page = sealed(42, PageType::BTreeInner, 9, fill);
        page.as_bytes_mut()[bit / 8] ^= 1 << (bit % 8);
        prop_assert!(page.verify(PageId(42), ALGO).is_err());
    }

    /// A torn write leaves part of the new page and part of the old one.
    /// Tearing happens at sector boundaries (512 bytes or 4 KiB).
    #[test]
    fn torn_page_is_detected(
        old_fill in any::<u8>(),
        new_fill in any::<u8>(),
        sectors in 1usize..PAGE_SIZE / 512,
        new_first in any::<bool>(),
    ) {
        prop_assume!(old_fill != new_fill);
        let old = sealed(5, PageType::BTreeLeaf, 1, old_fill);
        let new = sealed(5, PageType::BTreeLeaf, 2, new_fill);
        let split = sectors * 512;
        let mut torn = PageBuf::zeroed();
        let (first, second) = if new_first { (&new, &old) } else { (&old, &new) };
        torn.as_bytes_mut()[..split].copy_from_slice(&first.as_bytes()[..split]);
        torn.as_bytes_mut()[split..].copy_from_slice(&second.as_bytes()[split..]);
        let torn_detected = matches!(
            torn.verify(PageId(5), ALGO),
            Err(StorageError::ChecksumMismatch { .. })
        );
        prop_assert!(torn_detected);
    }
}

#[test]
fn file_header_round_trips_and_keeps_backend_metadata() {
    let header = FileHeader::new(*b"0123456789abcdef");
    let mut page = PageBuf::zeroed();
    page.payload_mut()[100] = 0x5A; // backend metadata
    header.encode_into(&mut page);
    let decoded = FileHeader::decode(&page).unwrap();
    assert_eq!(decoded, header);
    assert_eq!(decoded.page_size, 8192);
    assert_eq!(decoded.checksum, ChecksumAlgorithm::Crc32c);
    assert_eq!(page.payload()[100], 0x5A);
}

/// Golden bytes for the file header (invariant 3).
#[test]
fn file_header_layout_is_stable() {
    let mut header = FileHeader::new([0xEE; 16]);
    header.features = Features {
        compat: 0x01,
        ro_compat: 0x02,
        incompat: 0x03,
    };
    let mut page = PageBuf::zeroed();
    header.encode_into(&mut page);
    let b = page.as_bytes();
    assert_eq!(b[6], 1, "page type is FileHeader");
    assert_eq!(&b[8..16], &[0; 8], "page id 0");
    let p = &b[PAGE_HEADER_SIZE..];
    assert_eq!(&p[0..8], b"URDRDB\r\n");
    assert_eq!(&p[8..10], &[1, 0]);
    assert_eq!(&p[10..12], &[0, 0]);
    assert_eq!(&p[12..16], &8192u32.to_le_bytes());
    assert_eq!(p[16], 1, "crc32c");
    assert_eq!(&p[17..24], &[0; 7]);
    assert_eq!(&p[24..32], &1u64.to_le_bytes());
    assert_eq!(&p[32..40], &2u64.to_le_bytes());
    assert_eq!(&p[40..48], &3u64.to_le_bytes());
    assert_eq!(&p[48..64], &[0xEE; 16]);
}

#[test]
fn file_header_rejects_bad_magic() {
    let mut page = PageBuf::zeroed();
    FileHeader::new([0; 16]).encode_into(&mut page);
    page.payload_mut()[0] = b'X';
    assert!(matches!(
        FileHeader::decode(&page),
        Err(StorageError::BadMagic)
    ));
    assert!(matches!(
        FileHeader::decode(&PageBuf::zeroed()),
        Err(StorageError::BadMagic)
    ));
}

#[test]
fn file_header_rejects_corruption() {
    let mut page = PageBuf::zeroed();
    FileHeader::new([0; 16]).encode_into(&mut page);
    page.payload_mut()[50] ^= 0x10;
    assert!(matches!(
        FileHeader::decode(&page),
        Err(StorageError::ChecksumMismatch { .. })
    ));
}

#[test]
fn file_header_rejects_other_page_size_and_checksum() {
    let mut header = FileHeader::new([0; 16]);
    header.page_size = 16384;
    let mut page = PageBuf::zeroed();
    header.encode_into(&mut page);
    assert!(matches!(
        FileHeader::decode(&page),
        Err(StorageError::UnsupportedPageSize(16384))
    ));

    let mut page = PageBuf::zeroed();
    FileHeader::new([0; 16]).encode_into(&mut page);
    page.payload_mut()[16] = 9;
    reseal_raw(&mut page);
    assert!(matches!(
        FileHeader::decode(&page),
        Err(StorageError::UnsupportedChecksum(9))
    ));
}

#[test]
fn file_header_rejects_wrong_page_type() {
    let mut page = PageBuf::zeroed();
    FileHeader::new([0; 16]).encode_into(&mut page);
    page.as_bytes_mut()[6] = PageType::Free as u8;
    reseal_raw(&mut page);
    assert!(matches!(
        FileHeader::decode(&page),
        Err(StorageError::WrongPageType { .. })
    ));
}

#[test]
fn feature_rules() {
    let none = Features::default();
    assert!(none.check_open(true).is_ok());

    let compat = Features {
        compat: 1 << 5,
        ..Features::default()
    };
    assert!(
        compat.check_open(true).is_ok(),
        "unknown compat features are ignored"
    );

    let ro = Features {
        ro_compat: 1 << 3,
        ..Features::default()
    };
    assert!(ro.check_open(false).is_ok(), "read-only open is allowed");
    assert!(matches!(
        ro.check_open(true),
        Err(StorageError::ReadOnlyFeatures(8))
    ));

    let mvcc = Features {
        incompat: Features::INCOMPAT_MVCC_UNDO,
        ..Features::default()
    };
    assert!(
        mvcc.check_open(true).is_ok(),
        "this build knows MVCC undo pages"
    );

    let incompat = Features {
        incompat: 1 << 1,
        ..Features::default()
    };
    assert!(matches!(
        incompat.check_open(false),
        Err(StorageError::IncompatibleFeatures(2))
    ));
}

#[test]
fn page_offsets() {
    assert_eq!(PageId(0).file_offset(), Some(0));
    assert_eq!(PageId(3).file_offset(), Some(3 * 8192));
    assert_eq!(PageId(u64::MAX).file_offset(), None);
}
