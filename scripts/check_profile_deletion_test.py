"""The Chromium patch must divert both guarded and manual profile removals."""

from pathlib import Path
import re
import unittest


def unconditional_gateway(patch):
    body = patch.split(" void DeleteProfileHelper::MaybeScheduleProfileForDeletion(", 1)[-1]
    lines = [line[1:].split("//", 1)[0] for line in body.splitlines()
             if line.startswith("+") or line.startswith(" ")]
    return re.match(
        r".*?deletion_source,base::RepeatingCallback<bool\(\)>authorize\)\{"
        r"if\(tangent::DivertProfileDeletion\(profile_dir,callback,deletion_source,"
        r"authorize\)\)\{return;\}CHECK\(profiles::IsMultipleProfilesEnabled\(\)\);",
        "".join("".join(lines).split()),
    ) is not None


class ProfileDeletionWiring(unittest.TestCase):
    def test_guarded_removals_also_protect_shells(self):
        path = Path(__file__).resolve().parents[1] / "tangent-chromium/patches/signin.patch"
        patch = path.read_text()
        self.assertTrue(unconditional_gateway(patch))
        broken = patch.replace("if (tangent::DivertProfileDeletion(",
                               "if (!authorize && tangent::DivertProfileDeletion(")
        self.assertFalse(unconditional_gateway(broken))


if __name__ == "__main__":
    unittest.main()
