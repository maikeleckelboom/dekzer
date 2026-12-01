use media_core::VerifiedSource;
use sha2::{Digest, Sha256};
use std::fs;

fn picture(role: u32, data: &[u8]) -> Vec<u8> {
    let mut b = role.to_be_bytes().to_vec();
    for field in [b"image/png".as_slice(), b"label"] {
        b.extend((field.len() as u32).to_be_bytes());
        b.extend(field)
    }
    for number in [10, 12, 24, 0, data.len() as u32] {
        b.extend(number.to_be_bytes())
    }
    b.extend(data);
    b
}
fn flac(pictures: &[Vec<u8>]) -> Vec<u8> {
    let mut b = b"fLaC".to_vec();
    b.extend([0, 0, 0, 34]);
    b.extend([0; 34]);
    for (i, p) in pictures.iter().enumerate() {
        b.push(6 | if i + 1 == pictures.len() { 128 } else { 0 });
        b.extend(&(p.len() as u32).to_be_bytes()[1..]);
        b.extend(p)
    }
    b.extend([0xff, 0xf8, 0, 1]);
    b
}
#[test]
fn picture_descriptors_open_exact_revision_scoped_payloads() {
    let tmp = tempfile::tempdir().unwrap();
    let first = tmp.path().join("first.flac");
    let next = tmp.path().join("reordered.flac");
    let back = picture(4, b"back");
    let front = picture(3, b"front");
    fs::write(&first, flac(&[back.clone(), front.clone()])).unwrap();
    fs::write(&next, flac(&[front, back])).unwrap();
    let a = VerifiedSource::open(&first).unwrap();
    let b = VerifiedSource::open(&next).unwrap();
    let v = a.flac_pictures(&|| true).unwrap();
    assert_eq!(
        (v[0].picture_type, v[1].ordinal, v[1].description.as_str()),
        (4, 1, "label")
    );
    assert_eq!(v[1].encoded_length(), 5);
    assert_eq!(
        a.open_flac_picture(&v[1])
            .unwrap()
            .digest(&|| true)
            .unwrap(),
        <[u8; 32]>::from(Sha256::digest(b"front"))
    );
    assert!(b.open_flac_picture(&v[1]).is_err());
    let reordered = b.flac_pictures(&|| true).unwrap();
    assert_eq!(
        b.open_flac_picture(&reordered[0])
            .unwrap()
            .digest(&|| true)
            .unwrap(),
        <[u8; 32]>::from(Sha256::digest(b"front"))
    );
    assert!(b.flac_pictures(&|| false).is_err());
}
#[test]
fn malformed_payload_and_overlong_descriptor_fail_before_allocation() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("damaged.flac");
    let mut p = picture(3, b"front");
    p.pop();
    fs::write(&f, flac(&[p])).unwrap();
    assert!(
        VerifiedSource::open(&f)
            .unwrap()
            .flac_pictures(&|| true)
            .is_err()
    );
    let mut p = picture(3, b"front");
    p[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
    fs::write(&f, flac(&[p])).unwrap();
    assert!(
        VerifiedSource::open(&f)
            .unwrap()
            .flac_pictures(&|| true)
            .is_err()
    );
}
