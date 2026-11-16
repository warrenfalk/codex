import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "codex-rs/scripts"))
import run_locked_python_tool as runner


class PythonFormatterWrapperTest(unittest.TestCase):
    def test_wrapper_receives_ruff_from_the_locked_environment(self) -> None:
        with TemporaryDirectory() as temp:
            args = ["runner", "--project", "scripts", "ruff", "format", "."]
            wrapper = "/formatter tools/ruff-wrapper"
            with (
                patch.object(sys, "argv", args),
                patch.dict(runner.os.environ, {"CODEX_RUFF_WRAPPER": wrapper}),
                patch.object(runner, "TemporaryDirectory") as temporary_directory,
                patch.object(runner.subprocess, "check_output"),
                patch.object(runner.subprocess, "run"),
                patch.object(runner.subprocess, "call", return_value=0) as call,
            ):
                temporary_directory.return_value.__enter__.return_value = temp
                self.assertEqual(runner.main(), 0)

            executable = "Scripts/ruff.exe" if runner.os.name == "nt" else "bin/ruff"
            self.assertEqual(
                call.call_args.args[0],
                [
                    "uv",
                    "--project",
                    "scripts",
                    "run",
                    "--no-sync",
                    "--active",
                    "--",
                    wrapper,
                    str(Path(temp) / ".venv" / executable),
                    "format",
                    ".",
                ],
            )


if __name__ == "__main__":
    unittest.main()
