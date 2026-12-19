"""Offline tests for rejecting false positives in the Mac delivery log."""

import unittest
import uuid

from delivery import verify_mac


class DeliveryTests(unittest.TestCase):
    def setUp(self):
        self.run = uuid.uuid4()
        zone = f"zone=TodosDelivery-{str(self.run).upper()}"
        self.registered = f"DELIVERY_REGISTERED {zone}"
        self.subscribed = f"DELIVERY_SUBSCRIBED {zone}"
        self.received = f"DELIVERY_RECEIVED {zone} unfocused=true"
        self.sync = f"DELIVERY_SYNC {zone} trigger=unfocused-push before=1 after=2 accepted=0 early_ms=42"
        self.poll = f"DELIVERY_SYNC {zone} trigger=poll before=1 after=2 accepted=0 early_ms=0"

    def test_requires_matching_early_push(self):
        ready = [self.registered, self.subscribed]
        proof = [*ready, self.received, self.sync]
        self.assertEqual(verify_mac(proof, self.run, False), self.sync)
        with self.assertRaises(ValueError):
            verify_mac(proof, uuid.uuid4(), False)
        for invalid in [
            proof[1:], proof[::-1], [*ready, self.sync],
            [self.registered, self.received, self.sync],
            [*ready, self.received.replace("true", "false"), self.sync],
            [*proof[:-1], self.poll], [*proof[:-1], self.sync.replace("early_ms=42", "early_ms=0")],
            [*proof[:-1], self.sync.replace("accepted=0", "accepted=1")],
            [*proof[:-1], self.sync.replace("unfocused-push", "activation")],
            [*proof[:-1], self.sync.replace("after=2", "after=1")],
        ]:
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                verify_mac(invalid, self.run, False)

    def test_poll_cannot_pass_as_push(self):
        self.assertEqual(verify_mac([self.poll], self.run, True), self.poll)
        with self.assertRaises(ValueError):
            verify_mac([self.registered, self.subscribed, self.received, self.sync], self.run, True)


if __name__ == "__main__":
    unittest.main()
