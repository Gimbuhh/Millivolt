"""Regression fixtures are inert text. No game, driver or Win32 call is involved."""
import unittest

from check_game_interaction import REVIEWED, import_issues, source_issues


class GameInteractionPolicy(unittest.TestCase):
    def test_sensitive_source_including_literal_lookup(self):
        for symbol in ("ReadProcessMemory", "WriteProcessMemory", "CreateRemoteThread",
                       "SetWindowsHookExW", "SendInput", "PROCESS_VM_READ"):
            with self.subTest(symbol=symbol):
                self.assertTrue(list(source_issues("new.rs", f'lookup("{symbol}")')))

    def test_review_is_bound_to_one_line_and_path(self):
        path = "crates/win32/src/process.rs"
        line = REVIEWED[path][-1]
        self.assertFalse(list(source_issues(path, line)))
        self.assertTrue(list(source_issues("other.rs", line)))
        self.assertTrue(list(source_issues(path, line.replace("false", "true"))))
        self.assertEqual(len(list(source_issues(path, line + "\n" + line))), 1)

    def test_dependency_exception_does_not_allow_source_call(self):
        self.assertTrue(list(source_issues("apps/desktop/src/main.rs", "SendInput();")))

    def test_import_exception_is_bound_to_image_dll_and_symbol(self):
        output = "    USER32.dll\n                     0 SendInput\n"
        self.assertFalse(list(import_issues("millivolt.exe", output)))
        self.assertTrue(list(import_issues("millivolt-overlay.exe", output)))
        self.assertTrue(list(import_issues("millivolt.exe", output.replace("USER32", "OTHER"))))
        self.assertTrue(list(import_issues("millivolt.exe", output + "    1AF SetWindowsHookExW\n")))

    def test_missing_imports_fail_closed(self):
        with self.assertRaises(ValueError):
            list(import_issues("millivolt.exe", "Unexpected format"))


if __name__ == "__main__":
    unittest.main()
