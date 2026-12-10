//! Use an NTFS journal stamp only to reuse a verified catalog observation.
//! Unwitnessed or changed sources and explicit byte verification take the full read path.
use super::{
    AUDIO, Cache, Connection, Evidence, FileInfo, RootId, ScanMode, Stamp, inside, library, params,
    path_key,
};
use std::{
    fs::{File, OpenOptions},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{GetFinalPathNameByHandleW, VOLUME_NAME_GUID},
    System::{
        IO::DeviceIoControl,
        Ioctl::{FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_FILE_USN_DATA},
    },
};

// FSCTL_READ_FILE_USN_DATA uses METHOD_NEITHER. NTFS requires aligned
// caller buffers even though the variable-length record is parsed as bytes.
#[repr(align(8))]
struct Aligned<const N: usize>([u8; N]);

fn ioctl(file: &File, code: u32, input: &[u8], output: &mut [u8]) -> Option<usize> {
    let mut count = 0;
    // The synchronous file handle and both byte buffers live through the call.
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            code,
            (!input.is_empty()).then_some(input.as_ptr().cast()),
            input.len() as u32,
            Some(output.as_mut_ptr().cast()),
            output.len() as u32,
            Some(&mut count),
            None,
        )
    }
    .ok()?;
    Some(count as usize)
}

/// The volume GUID follows the opened handle through mount points. Accept only
/// the unnamed data stream, positive V2 file references and a live journal.
fn witness(file: &File) -> Option<Vec<u8>> {
    let mut path = vec![0u16; 512];
    let name = |p: &mut [u16]| unsafe {
        GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), p, VOLUME_NAME_GUID) as usize
    };
    let mut n = name(&mut path);
    if n >= path.len() && n <= 32768 {
        path.resize(n, 0);
        n = name(&mut path);
    }
    if n == 0 || n >= path.len() {
        return None;
    }
    let path = &path[..n];
    let prefix = r"\\?\Volume{";
    if !path.starts_with(&prefix.encode_utf16().collect::<Vec<_>>())
        || path.contains(&u16::from(b':'))
    {
        return None;
    }
    let end = path.iter().position(|u| *u == u16::from(b'}'))? + 1;
    if end != prefix.len() + 37 || path.get(end) != Some(&u16::from(b'\\')) {
        return None;
    }
    let mut journal = [0u8; 128];
    if ioctl(file, FSCTL_QUERY_USN_JOURNAL, &[], &mut journal)? < 56 {
        return None;
    }
    let epoch = u64::from_le_bytes(journal[..8].try_into().ok()?);
    let next = i64::from_le_bytes(journal[16..24].try_into().ok()?);
    let lowest = i64::from_le_bytes(journal[24..32].try_into().ok()?);
    let mut output = Aligned([0u8; 1024]);
    let input = Aligned([2, 0, 2, 0]);
    // READ_FILE_USN_DATA requests USN_RECORD_V2 (64-bit file reference).
    let bytes = ioctl(file, FSCTL_READ_FILE_USN_DATA, &input.0, &mut output.0)?;
    let record = &output.0;
    if bytes < 60 || record[4..6] != 2u16.to_le_bytes() {
        return None;
    }
    let id = u64::from_le_bytes(record[8..16].try_into().ok()?);
    let usn = i64::from_le_bytes(record[24..32].try_into().ok()?);
    if epoch == 0 || id == 0 || usn <= 0 || usn < lowest || usn >= next {
        return None;
    }
    let mut key = Vec::with_capacity(end * 2 + 24);
    key.extend(path[..end].iter().flat_map(|u| u.to_le_bytes()));
    key.extend(epoch.to_le_bytes());
    key.extend(id.to_le_bytes());
    key.extend(usn.to_le_bytes());
    Some(key)
}

pub(super) fn cached(
    db: &Connection,
    cache: &Cache,
    path: &Path,
    owner: Option<(&str, RootId)>,
) -> Option<(FileInfo, File)> {
    // Deny writes and replacement while sampling the path and its journal.
    let pin = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)
        .ok()?;
    let key = path_key(path);
    let stamp = Stamp::from_metadata(&pin.metadata().ok()?)?;
    let token = witness(&pin)?;
    let container: [u8; 32] = cache
        .0
        .prepare_cached("SELECT container FROM catalog_verification WHERE path=? AND witness=?")
        .ok()?
        .query_row(params![path.as_os_str().as_encoded_bytes(), token], |r| {
            r.get(0)
        })
        .ok()?;
    let evidence = Evidence::read(path, false, &stamp)?;
    let (audio_scheme, audio) = db
        .prepare_cached(
            "SELECT audio_scheme,verified_audio FROM files
        WHERE path_key=? AND kind=0 AND present AND verified_container=? AND size=? AND modified=?
        AND volume=? AND file_index=? AND digest=? AND sample=?",
        )
        .ok()?
        .query_row(
            params![
                key,
                container,
                stamp.bytes,
                stamp.modified,
                evidence.volume,
                evidence.index,
                evidence.digest,
                evidence.sample
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()?;
    let current = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)
        .ok()?;
    if witness(&current)? != token {
        return None;
    }
    Some((
        FileInfo {
            header: None,
            path: path.into(),
            owner: owner.and_then(|(prefix, id)| inside(prefix, &key).then_some(id)),
            key,
            name: library::folder_name(path),
            kind: AUDIO,
            size: stamp.bytes,
            modified: stamp.modified,
            evidence,
            container,
            audio,
            audio_scheme,
        },
        pin,
    ))
}

pub(super) fn audio(
    db: &Connection,
    cache: Option<&Cache>,
    mode: ScanMode,
    path: &Path,
    owner: Option<(&str, RootId)>,
    alive: &dyn Fn() -> bool,
) -> Option<FileInfo> {
    let Some(cache) = cache else {
        return FileInfo::audio(path, owner, alive);
    };
    if mode == ScanMode::Discover
        && let Some((mut info, pin)) = cached(db, cache, path, owner)
    {
        info.header = super::ObservedHeader::read(path, pin, alive).ok()?;
        return Some(info);
    }
    let verified = media_core::VerifiedSource::open_while(path, alive).ok()?;
    let info = FileInfo::from_verified(path, &verified, AUDIO, owner, alive)?;
    remember(cache, &info, &verified);
    Some(info)
}

pub(super) fn same_locator(pin: &File, path: &Path) -> bool {
    let a = witness(pin);
    a.is_some() && File::open(path).ok().and_then(|f| witness(&f)) == a
}

pub(super) fn remember(cache: &Cache, info: &FileInfo, verified: &media_core::VerifiedSource) {
    if let Some(token) = verified.reader().ok().and_then(|f| witness(&f)) {
        let _ = cache
            .0
            .prepare_cached(
                "INSERT INTO catalog_verification VALUES(?,?,?)
            ON CONFLICT(path) DO UPDATE SET witness=excluded.witness,container=excluded.container",
            )
            .and_then(|mut s| {
                s.execute(params![
                    info.path.as_os_str().as_encoded_bytes(),
                    token,
                    info.container
                ])
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};

    #[test]
    fn unchanged_audio_reuses_only_a_current_verified_journal_receipt() -> anyhow::Result<()> {
        let fixture_volume = std::env::var_os("DEKZER_TEST_JOURNAL_DIR");
        let temp = match &fixture_volume {
            Some(dir) => tempfile::tempdir_in(dir)?,
            None => tempfile::tempdir()?,
        };
        let root_path = temp.path().join("collection");
        std::fs::create_dir(&root_path)?;
        let path = root_path.join("track.wav");
        media_core::fixtures::stereo_wav(&path, 32000, 160000);
        // Unsupported filesystems always take the full verification path.
        if witness(&File::open(&path)?).is_none() {
            anyhow::ensure!(
                fixture_volume.is_none(),
                "Expected an NTFS journal witness at {}",
                path.display()
            );
            eprintln!("Journal witness unavailable on the fixture volume");
            return Ok(());
        }
        let cache = Cache::open(&temp.path().join("cache"))?;
        let mut store =
            crate::store::Store::open(&temp.path().join("profile").join(crate::schema::FILE_NAME))?;
        let id = store.add_root(&root_path)?;
        crate::store::index_root(&mut store, id, Some(&cache), &|| true, &mut |_| {})?;
        let (before, _) = cached(&store.db, &cache, &path, None).expect("unchanged verified audio");
        eprintln!(
            "Reused the initial verified audio receipt at {}",
            path.display()
        );
        let original = path.metadata()?;
        let timestamp = original.modified()?;
        let mut file = OpenOptions::new().write(true).open(&path)?;
        file.seek(SeekFrom::Start(128 << 10))?;
        file.write_all(b"changed audio")?;
        file.set_modified(timestamp)?;
        drop(file);
        assert_eq!(path.metadata()?.len(), original.len());
        assert_eq!(path.metadata()?.modified()?, timestamp);
        assert!(cached(&store.db, &cache, &path, None).is_none());
        eprintln!(
            "Rejected the stale receipt after a same-size interior write with restored mtime"
        );
        crate::store::scan_root(
            &mut store,
            id,
            Some(&cache),
            ScanMode::Discover,
            &|| true,
            &mut |_| {},
        )?;
        let (after, _) = cached(&store.db, &cache, &path, None).expect("updated verified audio");
        assert_ne!(before.container, after.container);
        assert_ne!(before.audio, after.audio);
        eprintln!("Discovery produced changed container and audio identities");
        cache
            .0
            .execute("UPDATE catalog_verification SET witness=zeroblob(16)", [])?;
        assert!(cached(&store.db, &cache, &path, None).is_none());
        eprintln!("Rejected the invalid witness");
        Ok(())
    }
}
