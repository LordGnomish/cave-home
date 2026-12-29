# Files that the program of 29 December 2026 wrote

Each later program has to read them, so nobody writes them again. They are in
the folders `tests/written-2026-12-29` of three crates: here, in
`cave-home-backup` and in `cave-home-matter`. Every name, key and value is
invented.

The program was that of commit 3c53d9778cf05bd5922917f4e8ac436cfeab5dfe, with
`rusqlite` 0.32.1 (SQLite 3.46.0), `age` 0.11.5 and `p256` 0.13.2. These calls
to its crates made the files:

- **Database.** `SqliteStore::open`, `first_days` of `written_before.rs`, and
  closed: `kine.db`. Opened again, and `last_minute`: `kine.db-wal`, copied
  while the store was open.
- **Copy.** `Backup::new` for the folder that `tests/copies/before.rs` expects,
  the program 1.4.0 and the name "Our home"; `by_clock` with a `TestClock` at
  2026-12-29 02:17 UTC; `choose("/media/stick")`. In `backup.json`, `key` became
  the locking half of the key in that test, and `home` 0123456789abcdef. Then,
  with the stick empty again, `choose` and `make`.
- **Matter.** `matter-home.json` by hand: the key `[1; 32]`, the root
  `Certificate::of_home(&key, 1)`, the fabric 3, the hub 4, the epoch `[2; 16]`,
  no device. `Store::open` and `put` with the `Known` of `tests/home/before.rs`
  wrote it anew. `device.txt` is `authority().root()` and
  `authority().certify(5, …)` for the key `[6; 32]`.

Made again, most of them get another sum, because chance has a part in them.
These are the SHA-256 sums:

    5908a2bbcfef23b4ebe6ffb77a954796dab01847fc1a586cd057c8a62e5f7aba  kine.db
    efa1489c9ac7be3bd5bef2895dc820674486f098389bff2142235ccf36ca9ceb  kine.db-wal
    61338f721416c5bd04c0fceaeeda275d7c8859c17aace0f6e34702175bdb49bf  cave-home-2026-12-29-021700Z.age
    8472ad7f44277f78322ea72f7ae8dcabc168e8bebe87c43976bf4dd67366c4a3  matter-home.json
    4826edee3b3fdf900c57d0c18055cc496fb8d5c2392407b0509cceca0476b80a  device.txt
