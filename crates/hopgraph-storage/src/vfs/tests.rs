use super::*;
use hopgraph_core::ErrorCode;

/// A fresh directory on local disk, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("hopgraph-vfs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `test` on local disk and in memory, each with an empty directory.
fn on_both(name: &str, test: impl Fn(&Vfs, &Path)) {
    let scratch = Scratch::new(name);
    test(&Vfs::local(), &scratch.0);
    let memory = Vfs::memory();
    memory.create_dir_all(Path::new("/work")).unwrap();
    test(&memory, Path::new("/work"));
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 % 251) as u8).collect()
}

fn write(vfs: &Vfs, path: &Path, bytes: &[u8]) {
    let mut file = vfs.create(path).unwrap();
    file.write_all(bytes).unwrap();
    file.finish().unwrap();
}

#[test]
fn files_written_through_the_vfs_read_back_through_every_path() {
    on_both("roundtrip", |vfs, dir| {
        let path = dir.join("part.nbr");
        let body = pattern(3000);
        let mut file = vfs.create(&path).unwrap();
        file.write_all(&[0xFF; 64]).unwrap();
        file.write_all(&body[..10]).unwrap();
        file.pad_to(64).unwrap();
        assert_eq!(file.position(), 128);
        file.pad_to(64).unwrap();
        assert_eq!(file.position(), 128, "already aligned");
        file.write_all(&body).unwrap();
        file.write_at(0, b"HOPGFILE").unwrap();
        assert_eq!(file.position(), 3128, "a patch doesn't move appends");
        file.write_all(b"end").unwrap();
        file.finish().unwrap();

        let mut expected = b"HOPGFILE".to_vec();
        expected.extend([0xFF; 56]);
        expected.extend(&body[..10]);
        expected.extend([0; 54]);
        expected.extend(&body);
        expected.extend(b"end");

        assert_eq!(vfs.kind(&path).unwrap(), Some(Kind::File { len: 3131 }));
        let file = vfs.open_read(&path).unwrap();
        assert_eq!(file.len(), 3131);
        let mut back = vec![0; 3131];
        file.read_exact_at(0, &mut back).unwrap();
        assert_eq!(back, expected);
        assert_eq!(file.read_at(3000, &mut back).unwrap(), 131);
        let short = file.read_exact_at(3100, &mut back[..100]).unwrap_err();
        assert_eq!(short.code(), ErrorCode::IoError);

        for advice in [Advice::Normal, Advice::Random, Advice::Sequential] {
            let map = file.map(advice).unwrap();
            assert_eq!(map.bytes(), &expected[..]);
            map.will_need(&[0..64, 1000..1500, 3000..9000]).unwrap();
            let blocks = map.blocks(128..3131, 64);
            assert_eq!(blocks.whole, &expected[128..3072]);
            assert_eq!(blocks.tail_len, 59);
            assert_eq!(&blocks.tail[..59], &expected[3072..]);
            assert!(blocks.tail[59..].iter().all(|&b| b == 0));
        }
    });
}

#[test]
fn every_scan_path_hands_over_the_same_chunks() {
    on_both("scan", |vfs, dir| {
        let path = dir.join("big.bin");
        let bytes = pattern(100_003);
        write(vfs, &path, &bytes);
        let file = vfs.open_read(&path).unwrap();
        let collect = |range: Range<u64>, path: ScanPath| {
            let mut chunks = Vec::new();
            file.scan(range, 4096, path, |offset, chunk| {
                chunks.push((offset, chunk.to_vec()));
                Ok(())
            })
            .unwrap();
            chunks
        };
        for range in [
            0..100_003,
            17..90_000,
            99_000..200_000,
            5..5,
            300_000..400_000,
        ] {
            let mapped = collect(range.clone(), ScanPath::Map);
            assert_eq!(collect(range.clone(), ScanPath::Read), mapped);
            assert_eq!(collect(range.clone(), ScanPath::Auto), mapped);
            let start = range.start.min(100_003);
            let joined: Vec<u8> = mapped.iter().flat_map(|c| c.1.clone()).collect();
            assert_eq!(
                joined,
                &bytes[start as usize..range.end.min(100_003) as usize]
            );
            for (k, (offset, chunk)) in mapped.iter().enumerate() {
                assert_eq!(*offset, start + k as u64 * 4096);
                assert!(chunk.len() == 4096 || k + 1 == mapped.len());
            }
        }

        let mut seen = 0;
        let stopped = file.scan(0..100_003, 1000, ScanPath::Read, |_, _| {
            seen += 1;
            if seen == 3 {
                Err(Error::new(ErrorCode::Cancelled, "stop"))
            } else {
                Ok(())
            }
        });
        assert_eq!(stopped.unwrap_err().code(), ErrorCode::Cancelled);
        assert_eq!(seen, 3);
    });
}

/// The issue's acceptance: a file opened read-only is never written. The file is made
/// read-only at the OS level first, so any open asking for write access would fail; then every
/// read path runs and the bytes and modification time are checked.
#[test]
fn a_file_opened_read_only_is_never_written() {
    let scratch = Scratch::new("read-only");
    let path = scratch.0.join("input.bin");
    let bytes = pattern(1 << 20);
    std::fs::write(&path, &bytes).unwrap();
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions.clone()).unwrap();
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();

    let vfs = Vfs::local();
    let file = vfs.open_read(&path).unwrap();
    for advice in [Advice::Normal, Advice::Random, Advice::Sequential] {
        let map = file.map(advice).unwrap();
        map.will_need(&[0..4096, 500_000..600_000]).unwrap();
        assert_eq!(map.bytes(), &bytes[..]);
    }
    for scan in [ScanPath::Map, ScanPath::Read, ScanPath::Auto] {
        let mut total = 0;
        file.scan(0..u64::MAX, 65_536, scan, |_, chunk| {
            total += chunk.len();
            Ok(())
        })
        .unwrap();
        assert_eq!(total, bytes.len());
    }
    let mut buffer = vec![0; 4096];
    file.read_exact_at(12_345, &mut buffer).unwrap();
    drop(file);

    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        before
    );
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(&path, permissions).unwrap();
}

#[test]
fn concurrent_reads_of_one_file_from_many_threads() {
    on_both("threads", |vfs, dir| {
        let path = dir.join("shared.bin");
        let bytes = pattern(1 << 20);
        write(vfs, &path, &bytes);
        let file = vfs.open_read(&path).unwrap();
        std::thread::scope(|s| {
            for t in 0..8u64 {
                let (file, bytes) = (&file, &bytes);
                s.spawn(move || {
                    let mut buffer = vec![0u8; 3001];
                    for i in 0..100u64 {
                        let offset = (t * 104_729 + i * 7919) % (bytes.len() as u64 - 3001);
                        file.read_exact_at(offset, &mut buffer).unwrap();
                        assert_eq!(&buffer[..], &bytes[offset as usize..][..3001]);
                    }
                });
            }
        });
    });
}

#[test]
fn directories_renames_and_removal() {
    on_both("dirs", |vfs, dir| {
        let generation = dir.join("gen-1");
        vfs.create_dir_all(&generation.join("topology")).unwrap();
        write(vfs, &generation.join("topology/b.nbr"), b"bb");
        write(vfs, &generation.join("topology/a.dir"), b"a");
        write(vfs, &generation.join("MANIFEST.tmp"), b"new");
        write(vfs, &generation.join("MANIFEST"), b"old");
        assert_eq!(
            vfs.list(&generation).unwrap(),
            ["MANIFEST", "MANIFEST.tmp", "topology"]
        );
        assert_eq!(
            vfs.list(&generation.join("topology")).unwrap(),
            ["a.dir", "b.nbr"]
        );

        // A reader keeps the file it opened while a rename replaces the name.
        let old = vfs.open_read(&generation.join("MANIFEST")).unwrap();
        let old_map = old.map(Advice::Normal).unwrap();
        vfs.rename(
            &generation.join("MANIFEST.tmp"),
            &generation.join("MANIFEST"),
        )
        .unwrap();
        vfs.sync_dir(&generation).unwrap();
        assert_eq!(old_map.bytes(), b"old");
        let mut back = [0; 3];
        vfs.open_read(&generation.join("MANIFEST"))
            .unwrap()
            .read_exact_at(0, &mut back)
            .unwrap();
        assert_eq!(&back, b"new");
        drop((old, old_map));

        // Directories move with everything in them.
        let saved = dir.join("saved");
        vfs.rename(&generation, &saved).unwrap();
        assert_eq!(vfs.kind(&generation).unwrap(), None);
        assert_eq!(vfs.kind(&saved).unwrap(), Some(Kind::Dir));
        assert_eq!(
            vfs.kind(&saved.join("topology/b.nbr")).unwrap(),
            Some(Kind::File { len: 2 })
        );

        vfs.remove_file(&saved.join("topology/a.dir")).unwrap();
        assert_eq!(vfs.list(&saved.join("topology")).unwrap(), ["b.nbr"]);
        vfs.remove_dir_all(&saved).unwrap();
        assert_eq!(vfs.kind(&saved).unwrap(), None);
        assert!(vfs.list(dir).unwrap().is_empty());
    });
}

#[test]
fn failures_carry_codes_and_paths() {
    on_both("errors", |vfs, dir| {
        let missing = dir.join("missing.bin");
        let error = vfs.open_read(&missing).unwrap_err();
        assert_eq!(error.code(), ErrorCode::NotFound);
        assert_eq!(error.details()[0].1, missing.display().to_string());
        assert_eq!(
            vfs.create(&dir.join("no/such/dir.bin")).unwrap_err().code(),
            ErrorCode::NotFound
        );
        write(vfs, &dir.join("once.bin"), b"1");
        let again = vfs.create(&dir.join("once.bin")).unwrap_err();
        assert_eq!(again.code(), ErrorCode::IoError, "files are created once");
        assert_eq!(vfs.list(&missing).unwrap_err().code(), ErrorCode::NotFound);
        assert_eq!(
            vfs.remove_file(&missing).unwrap_err().code(),
            ErrorCode::NotFound
        );
        assert_eq!(
            vfs.rename(&missing, &dir.join("x")).unwrap_err().code(),
            ErrorCode::NotFound
        );
    });
}

#[test]
fn an_empty_file_reads_maps_and_scans_as_nothing() {
    on_both("empty", |vfs, dir| {
        let path = dir.join("empty.bin");
        write(vfs, &path, b"");
        let file = vfs.open_read(&path).unwrap();
        assert!(file.is_empty());
        let map = file.map(Advice::Random).unwrap();
        assert!(map.is_empty());
        let blocks = map.blocks(0..100, 64);
        assert!(blocks.whole.is_empty() && blocks.tail.is_empty());
        for scan in [ScanPath::Map, ScanPath::Read] {
            file.scan(0..100, 64, scan, |_, _| panic!("no chunks"))
                .unwrap();
        }
    });
}

#[test]
fn in_memory_clones_share_files_and_readers_keep_snapshots() {
    let vfs = Vfs::memory();
    let clone = vfs.clone();
    write(&vfs, Path::new("a.bin"), b"first");
    let reader = clone.open_read(Path::new("/a.bin")).unwrap();
    write(&clone, Path::new("b.bin"), b"second");
    vfs.rename(Path::new("b.bin"), Path::new("./a.bin"))
        .unwrap();
    let mut back = [0; 5];
    reader.read_exact_at(0, &mut back).unwrap();
    assert_eq!(&back, b"first");
    assert_eq!(
        vfs.kind(Path::new("a.bin")).unwrap(),
        Some(Kind::File { len: 6 })
    );
    assert_eq!(vfs.list(Path::new("/")).unwrap(), ["a.bin"]);

    // A writer follows its file through a rename, as on local disk.
    let mut writer = vfs.create(Path::new("c.tmp")).unwrap();
    writer.write_all(b"late").unwrap();
    vfs.rename(Path::new("c.tmp"), Path::new("c.bin")).unwrap();
    writer.finish().unwrap();
    assert_eq!(
        vfs.kind(Path::new("c.bin")).unwrap(),
        Some(Kind::File { len: 4 })
    );
    let into_child = vfs.create_dir_all(Path::new("d/e"));
    assert!(into_child.is_ok());
    assert_eq!(
        vfs.rename(Path::new("d"), Path::new("d/e/f"))
            .unwrap_err()
            .code(),
        ErrorCode::IoError,
        "a directory can't move into itself"
    );
}
