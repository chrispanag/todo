# Verify compaction against CloudKit Development

Use the [Mac Development signing setup](../README.md#configure-cloudkit) on each participating Mac. Set `TODOS_MAC_PROFILE` and configure `TODOS_CLOUDKIT = Development`. Sign in to the same test iCloud account and use the same container everywhere. These tests make real CloudKit requests, consume development quota and can take several minutes.

The launcher signs a temporary library-test bundle. The native test helper checks the signed environment and restricts cleanup to the run's UUID. Compaction uses a fresh private `TodosDevelopment-<uuid>` zone, temporary SQLite stores, synthetic content and a test key derived from the run UUID. It never uses the app's Keychain items or production history. Keep real data out of this fixture.

## Three physical devices

Use three Macs running the same checkout. Start the writer on the first Mac.

```sh
python3 -B packaging/compaction.py --role writer
```

Wait for the writer to report its initial batch. Set `RUN` to the printed UUID on the second and third Macs. Run the observer command on the second Mac and the offline command on the third.

```sh
python3 -B packaging/compaction.py --role observer --run "$RUN"
python3 -B packaging/compaction.py --role offline --run "$RUN"
```

1. Wait until both peers report enrollment at cursor 1. The offline client has a staged outbox and a closed CloudKit session. You can now turn off networking on that Mac.
2. Press Return on the writer. Wait for it to report two retained records and interrupt cleanup. The interruption is between atomic maintenance passes. The writer drops both the sync engine and the CloudKit session.
3. Press Return on the observer. It opens a fresh session and completes cleanup. Wait for its confirmation.
4. Restore networking on the offline Mac and press Return. Copy the printed snapshot digest to the writer.
5. Press Return on the observer. Copy its digest to the writer, which compares both against its own snapshot and attempts zone removal.

## One Mac with three independent clients

For an automated run against the same CloudKit service, one Mac can host all three SQLite stores and sessions.

```sh
python3 -B packaging/compaction.py
```

## Acceptance criteria

Save the terminal output from each participating Mac. A passing run verifies all of the following.

- Each edit advances the real head once. The first snapshot covers 64 batches. The writer passes 130 and reaches 194, leaving 130 batches since the first snapshot.
- Two 270 KiB descriptions fit in separate inline batches. A separate native fetch verifies that slot zero holds a downloaded `ciphertextAsset` larger than 512 KiB with no inline ciphertext.
- After each pass a raw CloudKit fetch checks that slot zero exists and every retired record reports its own `CKErrorUnknownItem`. The verified ranges are 1–63, then 1–191 after 128 more deletions. Slots 192 and 193 are still present at interruption. The observer completes cleanup and verifies 1–193. A partial page that falls back to the snapshot cannot satisfy this check.
- The offline edit and independent new todo reconcile in one upload. Two further syncs on each device send nothing. Each checkpoint and portable snapshot agrees at cursor 195, including both lists and their order. The original tombstone, latest online title, exactly one offline conflict copy, offline addition and both large descriptions survive. All queues and staged outboxes are empty.

The writer attempts cleanup on success, test failure or a Rust panic. If the process is killed, connectivity fails or the account changes, check the Development private database in CloudKit Console for the exact run UUID and remove only that test zone. Never delete `TodosSyncV1`.

For an offline regression of the same sequence through the local stand-in, run `cargo test --locked --lib three_client_asset_cleanup_and_convergence`. Only the signed commands above exercise Apple's service.
