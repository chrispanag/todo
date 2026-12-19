# Verify CloudKit notification delivery

Follow the [Development signing setup](../README.md#development-setup) on a Mac and a physical iPhone using the same iCloud account. Export `TODOS_MAC_PROFILE` and leave `TODOLIST_DATA_DIR` unset. Build the Mac app from this checkout with `./packaging/bundle.sh`.

Each run has a new private zone, subscription and SQLite database. The apps derive a test key from the run UUID without consulting existing pairing keys. This works on a replacement phone with only its restored key. The UUID appears in logs, so use **synthetic data only**. Use a fresh UUID for each scenario and quit the test apps before cleanup.

On iOS the worker looks up an intentionally absent Keychain item unique to this run. It stores nothing. The locked test checks that no lookup occurs while the phone is locked and that a lookup occurs after unlocking.

## Run a two-device exchange

1. In a Mac terminal, create the temporary store and start the signed app. Keep this shell open.

   ```sh
   export TODOS_EXCHANGE_ID="$(uuidgen)"
   LOG="$PWD/target/delivery-$TODOS_EXCHANGE_ID.log"
   python3 -B packaging/delivery.py enroll
   target/release/Development/Todos.app/Contents/MacOS/todolist 2>"$LOG" &
   echo "$TODOS_EXCHANGE_ID"
   ```

   Only the Mac’s `enroll` command can create the delivery zone. Both apps require an existing zone. If enrollment stops before the first checkpoint, retry `enroll` with the same UUID and original iCloud account. If it already created the zone, you can also use the cleanup command in step 5.

   Wait for `DELIVERY_REGISTERED` and `DELIVERY_SUBSCRIBED` in the log. Switch to another app and leave the test window unfocused. Registration and subscription alone do not prove delivery.

2. In a second terminal, set `TODOS_EXCHANGE_ID` to the UUID printed above. Replace the device and team IDs. Pick one of the [iPhone scenarios](../README.md#verify-automatic-delivery) and run only the isolated test. This example tests a suspended, unlocked phone.

   ```sh
   TEST_RUNNER_TODOS_LIVE_SYNC=1 \
   TEST_RUNNER_TODOS_EXCHANGE_ID="$TODOS_EXCHANGE_ID" \
   TEST_RUNNER_TODOS_TEST_BACKGROUND=1 \
   xcodebuild test -project ios/Todos.xcodeproj -scheme Todos -configuration Debug \
     -destination 'platform=iOS,id=YOUR_DEVICE_ID' DEVELOPMENT_TEAM=YOURTEAMID \
     -parallel-testing-enabled NO -only-testing:TodosUITests/TodosUITests/testForegroundExchange
   ```

3. Wait for `EXCHANGE_READY`. In the locked scenario, lock the phone and allow data protection to engage first. Run this in the original Mac shell.

   ```sh
   python3 -B packaging/delivery.py write
   ```

   This queues a single edit. The Mac app uploads it automatically. The phone must receive the edit, delete it and upload the deletion. Save the Xcode result, including the **Delivery evidence** attachment.

4. After `EXCHANGE_DELETED`, check the Mac's log and local store without forcing a sync.

   ```sh
   python3 -B packaging/delivery.py check --log "$LOG"
   ```

   A pass requires registration, a matching notification while unfocused, and a download that started before the next poll. The log must show `trigger=unfocused-push before=1 after=2 accepted=0` with positive `early_ms`. The store must contain the specific deletion marker and have an empty queue. An activation, unrelated notification, local upload or poll cannot satisfy the check.

5. Quit the test Mac app and stop the phone test. Clean up after successes and failures.

   ```sh
   python3 -B packaging/delivery.py cleanup
   unset TODOS_EXCHANGE_ID
   ```

   Cleanup opens the existing Development zone and checks the account, container and run against the Mac’s enrollment record and any SQLite checkpoint. The Mac saves the record before requesting zone creation, so cleanup can verify ownership even if the first download failed. If the zone is missing or either record differs, cleanup leaves the Mac fixture in place. Check the UUID and original iCloud account before retrying. If CloudKit already deleted the zone, confirm its absence in the Development private database before removing the matching local fixture. Never delete the regular `TodosSyncV1` zone. The iPhone uses its temporary directory.

## Exercise missed notifications

For a two-device fallback test, use a fresh run and set `TODOS_DROP_PUSH=1` on the Mac app launch. Replace the background flag with `TEST_RUNNER_TODOS_DROP_PUSH=1` in the Xcode command. Keep the phone active. Both apps ignore matching push hints in this zone. Allow up to 120 seconds after the deletion, then use `check --log "$LOG" --expect-poll`. This requires a scheduled download and the same local deletion checks.

For a separate Mac-only check, run `python3 -B packaging/delivery.py poll`. This needs Development signing and iCloud, with no pairing or phone required. Two temporary clients share a disposable zone. Thirteen unchanged reads prime the idle counter. The writer then uploads a change while the reader has no subscription or activation signal. The test waits through the real 60-second interval, compares both snapshots and queues, and removes the zone.
