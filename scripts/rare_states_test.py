import json
from pathlib import Path
import tempfile
import unittest

import rare_states as gate


class RegistryTest(unittest.TestCase):
    source = (gate.UI / "state.rs").read_text()
    registry = gate.REGISTRY.read_text()

    def test_crash_metadata_on_screen(self):
        renderer = (gate.UI / "frame/secant_surfaces.rs").read_text()
        marker = "fn sad_tab_card("
        self.assertIn(marker, renderer)
        header, body = renderer.split(marker, 1)
        broken = header + marker + body.replace(
            "{", "{\n    let code = text(sad.error_code.clone());", 1)
        with self.assertRaisesRegex(ValueError, "error_code"):
            gate.check_crash_copy(broken)

    def test_unregistered_producer(self):
        with self.assertRaisesRegex(ValueError, "TransferNotice"):
            gate.check_producers([("frame/transfer.rs", "pub(crate) enum TransferNotice { Lost }")])

    def test_new_phase(self):
        broken = self.source.replace("enum UpdatePhase {", "enum UpdatePhase {\n    Suspended,")
        with self.assertRaisesRegex(ValueError, "Suspended"):
            gate.registry(self.registry, broken)

    def test_deleted_phase(self):
        broken = "\n".join(line for line in self.registry.splitlines()
                           if not line.startswith('STATE("preparing"'))
        with self.assertRaisesRegex(ValueError, "preparing"):
            gate.registry(broken, self.source)

    def test_removed_effect(self):
        broken = self.registry.replace(", &TangentRareStateTest::DisableAuto", "")
        with self.assertRaisesRegex(ValueError, "DisableAuto"):
            gate.registry(broken, self.source)

    def test_results(self):
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root)
            summary = directory / "summary.json"
            tests, pictures = gate.registry(self.registry, self.source)
            run = {test: [{"status": "SUCCESS"}] for test in tests}
            for name in pictures:
                (directory / name).write_bytes(b"png")
            def check():
                summary.write_text(json.dumps({"per_iteration_data": [run]}))
                gate.verify(summary, directory, tests, pictures)
            check()
            name = next(iter(pictures))
            (directory / name).unlink()
            with self.assertRaisesRegex(ValueError, "pictures"):
                check()
            test = next(iter(tests))
            run[test][0]["status"] = "SKIPPED"
            with self.assertRaisesRegex(ValueError, "unsuccessful"):
                check()
            del run[test]
            with self.assertRaisesRegex(ValueError, "missing"):
                check()


if __name__ == "__main__":
    unittest.main()
