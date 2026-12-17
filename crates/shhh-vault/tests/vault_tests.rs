use shhh_vault::{PackStore, PersonalDict, RangeRecord, RangeReconciler, VaultKey};
use tempfile::tempdir;

#[test]
fn personal_zstd_dict_shrinks_short_messages() {
    let samples: Vec<String> = (0..120)
        .map(|i| format!("Hey Sarah, are we still on for tacos at Veracruz around {}:30pm? #discord-dm", (i % 6) + 5))
        .collect();
    let dict = PersonalDict::train(&samples, 16_384).unwrap();
    let msg = b"Hey Sarah, are we still on for tacos at Veracruz around 7:30pm? #discord-dm";

    let plain_zstd = zstd::bulk::compress(msg, 3).unwrap();
    let dict_zstd = dict.compress(msg, 3).unwrap();
    let decoded = dict.decompress(&dict_zstd, 1024).unwrap();
    assert_eq!(decoded, msg);
    assert!(
        dict_zstd.len() < plain_zstd.len(),
        "personal dict ({} B) should beat plain zstd ({} B)",
        dict_zstd.len(),
        plain_zstd.len()
    );
}

#[test]
fn encrypted_packfile_vault_dedups_and_roundtrips() {
    let dir = tempdir().unwrap();
    let key = VaultKey::random();
    let mut store = PackStore::open(dir.path(), key.clone()).unwrap();

    // 40 KiB blob with repeated structure -> FastCDC chunks + dedup
    let mut blob = Vec::new();
    for i in 0..400 {
        blob.extend_from_slice(format!("message-{i:04}: encrypted shhh vault payload block!\n").as_bytes());
    }
    let chunks_a = store.put_blob(&blob).unwrap();
    let count_after_first = store.chunk_count();
    let chunks_b = store.put_blob(&blob).unwrap();
    assert_eq!(chunks_a, chunks_b);
    assert_eq!(store.chunk_count(), count_after_first); // 100% deduplicated!

    // Reopen with same key -> manifest MAC verifies and blob decrypts identically
    let reopened = PackStore::open(dir.path(), key).unwrap();
    let restored = reopened.get_blob(&chunks_a).unwrap();
    assert_eq!(restored, blob);

    // Wrong key rejects manifest immediately
    assert!(PackStore::open(dir.path(), VaultKey::random()).is_err());
}

#[test]
fn negentropy_reconciles_two_devices_with_tiny_diff() {
    let mut dev_a: Vec<RangeRecord> = (1..=1000)
        .map(|ts| RangeRecord { timestamp: ts, id: format!("m-{ts}") })
        .collect();
    let mut dev_b = dev_a.clone();

    dev_a.push(RangeRecord { timestamp: 420, id: "only-on-a".into() });
    dev_b.push(RangeRecord { timestamp: 777, id: "only-on-b-1".into() });
    dev_b.push(RangeRecord { timestamp: 778, id: "only-on-b-2".into() });

    let rec_a = RangeReconciler::new(dev_a);
    let rec_b = RangeReconciler::new(dev_b);

    let (need, have, rounds) = rec_a.reconcile_against(&rec_b, 0, 1024, 4);
    assert_eq!(have, vec!["only-on-a"]);
    assert_eq!(need.len(), 2);
    assert!(need.contains(&"only-on-b-1".to_owned()));
    assert!(need.contains(&"only-on-b-2".to_owned()));
    assert!(rounds < 40, "bisection should skip identical ranges (took {rounds})");
}
