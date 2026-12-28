from unittest import TestCase

from pressure_report import phases, speed_limit


class PressureReport(TestCase):
    def setUp(self):
        # A late update can hide missed deadlines on both sides of the burst.
        self.run = {
            "start_epoch_ms": 5000,
            "target_hz": 100,
            "scheduled_slots": 8,
            "updates": [[0, 0], [1, 10], [6, 60], [7, 70]],
            "skipped_slots": 4,
            "pressure": True,
            "on_stop": [True, True, {"start": 5030, "finish": 5050}],
        }

    def test_attribute_missed_deadlines_individually(self):
        self.assertEqual(phases(self.run), {"before": 1, "during": 2, "after": 1})

    def test_control_has_no_burst(self):
        self.run.update(pressure=False, on_stop=[True, True, None])
        self.assertEqual(phases(self.run), {"control": 4})

    def test_reject_inconsistent_measurement(self):
        with self.assertRaises(ValueError):
            phases({**self.run, "skipped_slots": 0})
        with self.assertRaises(ValueError):
            phases({**self.run, "on_stop": [True, True, {"start": 5070, "finish": 5060}]})

    def test_speed_limit(self):
        self.assertEqual(speed_limit("CPU_Scheduler_Limit = 100\n  CPU_Speed_Limit \t= 76"), 76)
        self.assertIsNone(speed_limit("unavailable"))
