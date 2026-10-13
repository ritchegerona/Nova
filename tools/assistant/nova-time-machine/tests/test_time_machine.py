import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from nova_time_machine import (TimeMachineError, apply, begin, core, done, forget, history,
                               latest, preview_undo, propose, say, undo)


class TimeMachineTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = Path(temp.name).resolve()
        self.root, self.store = self.temp / "project", self.temp / "store"
        self.root.mkdir()
        self.write("a.txt", "one\n")
        self.write("sub/b.txt", "two\n")
        self.original = self.tree()

    def write(self, name, content):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content if isinstance(content, bytes) else content.encode("utf-8"))

    def tree(self):
        return {p.relative_to(self.root).as_posix(): p.read_bytes() if p.is_file() else None
                for p in self.root.rglob("*")}

    def task(self, work):
        task_id = begin("work", self.root, self.store)
        work()
        done(task_id, self.store)
        return task_id

    def big_change(self):
        self.write("a.txt", "changed")
        self.write("new/deep/c.bin", b"\x00\xff")
        shutil.rmtree(self.root / "sub")

    def test_undo_and_redo(self):
        task_id = self.task(self.big_change)
        changed = self.tree()
        self.assertEqual(latest(self.root, self.store), task_id)
        result = undo(task_id, self.store)
        self.assertEqual((self.tree(), result["status"]), (self.original, "undone"))
        self.assertIsNone(latest(self.root, self.store))
        with self.assertRaises(TimeMachineError):
            undo(task_id, self.store)
        undo(result["undo_id"], self.store)  # redo
        self.assertEqual(self.tree(), changed)
        self.assertEqual(latest(self.root, self.store), task_id)
        undo(task_id, self.store)
        self.assertEqual(self.tree(), self.original)

    def test_later_edits_by_the_owner_are_kept(self):
        task_id = self.task(self.big_change)
        self.write("a.txt", "my own edit")
        self.write("mine.txt", "untouched by the task")
        self.assertEqual(preview_undo(task_id, self.store)["edited_since"], ["a.txt"])
        result = undo(task_id, self.store)
        self.assertEqual(result["status"], "partly_undone")
        tree = self.tree()
        self.assertEqual(tree["a.txt"], b"my own edit")
        self.assertIn("mine.txt", tree)
        self.assertIn("sub/b.txt", tree)
        self.assertNotIn("new", tree)
        self.assertIn("a.txt", say(result))

    def test_preview_writes_nothing_then_apply_and_undo(self):
        plan = propose("edit", self.root, {"a.txt": "uno\n", "n/x.txt": "Año", "sub/b.txt": None},
                       self.store)
        self.assertEqual(self.tree(), self.original)
        self.assertIn("-one\n+uno\n", plan["files"][0]["diff"])
        self.assertEqual([f["action"] for f in plan["files"]], ["change", "create", "delete"])
        result = apply(plan["plan_id"], self.store)
        self.assertEqual((self.root / "n/x.txt").read_text(encoding="utf-8"), "Año")
        self.assertEqual(result["deleted"], ["sub/b.txt"])
        undo(result["id"], self.store)
        self.assertEqual(self.tree(), self.original)

    def test_apply_refuses_if_file_changed_after_preview(self):
        plan = propose("edit", self.root, {"a.txt": "uno"}, self.store)
        self.write("a.txt", "owner was here")
        with self.assertRaises(TimeMachineError):
            apply(plan["plan_id"], self.store)
        self.assertEqual((self.root / "a.txt").read_text(), "owner was here")

    def test_failed_apply_is_rolled_back(self):
        plan = propose("edit", self.root, {"a.txt": "uno", "sub/b.txt": "dos"}, self.store)
        real, calls = core.write_atomic, []

        def flaky(path, *rest):
            calls.append(path)
            if len(calls) == 2:
                raise OSError("disk full")
            return real(path, *rest)
        with mock.patch.object(core, "write_atomic", flaky), self.assertRaises(TimeMachineError):
            apply(plan["plan_id"], self.store)
        self.assertEqual(self.tree(), self.original)

    def test_file_replaced_by_folder(self):
        def work():
            (self.root / "a.txt").unlink()
            self.write("a.txt/inner.txt", "x")
        task_id = self.task(work)
        self.assertEqual(undo(task_id, self.store)["status"], "undone")
        self.assertEqual(self.tree(), self.original)

    def test_folder_replaced_by_file_and_redo(self):
        def work():
            shutil.rmtree(self.root / "sub")
            self.write("sub", "now a file")
        task_id = self.task(work)
        result = undo(task_id, self.store)
        self.assertEqual((result["status"], self.tree()), ("undone", self.original))

    def test_too_big_file_is_reported(self):
        with mock.patch.object(core, "MAX_BYTES", 10):
            self.write("big.bin", b"x" * 50)
            task_id = self.task(lambda: self.write("big.bin", b"y" * 60))
            result = undo(task_id, self.store)
        self.assertEqual(result["cannot_undo"], ["big.bin"])
        self.assertIn("big.bin", say(result, "en"))

    def test_damaged_copy_is_not_restored(self):
        task_id = self.task(lambda: self.write("a.txt", "changed"))
        for blob in (self.store / "files").iterdir():
            blob.write_text("damaged")
        result = undo(task_id, self.store)
        self.assertEqual((result["failed"], self.tree()["a.txt"]), (["a.txt"], b"changed"))

    def test_bad_paths_are_refused(self):
        for path in ("../out.txt", str(self.temp / "out.txt"), "."):
            with self.subTest(path=path), self.assertRaises(TimeMachineError):
                propose("x", self.root, {path: "x"}, self.store)
        with self.assertRaises(TimeMachineError):
            undo("../../etc/passwd", self.store)

    @unittest.skipIf(os.name == "nt", "links need extra rights on Windows")
    def test_undo_never_writes_through_a_link(self):
        outside = self.temp / "outside"
        outside.mkdir()

        def work():
            shutil.rmtree(self.root / "sub")
            (self.root / "sub").symlink_to(outside)
        result = undo(self.task(work), self.store)
        self.assertEqual(list(outside.iterdir()), [])
        self.assertNotEqual(result["status"], "undone")

    @unittest.skipIf(os.name == "nt", "Windows has no executable bit")
    def test_file_mode_is_restored(self):
        (self.root / "a.txt").chmod(0o755)
        undo(self.task(lambda: (self.root / "a.txt").chmod(0o600)), self.store)
        self.assertEqual((self.root / "a.txt").stat().st_mode & 0o777, 0o755)

    def test_store_inside_root(self):
        self.store = self.root / ".nova"
        task_id = self.task(lambda: self.write("a.txt", "x"))
        self.assertEqual(history(self.store)[0]["modified"], ["a.txt"])
        self.assertEqual(undo(task_id, self.store)["status"], "undone")

    def test_forget_deletes_unused_copies(self):
        first = self.task(lambda: self.write("a.txt", "x"))
        second = self.task(lambda: self.write("a.txt", "y"))
        forget(first, self.store)
        self.assertEqual(undo(second, self.store)["status"], "undone")
        for record in list((self.store / "records").iterdir()):
            forget(record.stem, self.store)
        self.assertEqual(list((self.store / "files").iterdir()), [])

    def test_command_line(self):
        def call(action, **request):
            run = subprocess.run([sys.executable, "-m", "nova_time_machine", action],
                                 input=json.dumps({**request, "store": str(self.store)}).encode(),
                                 capture_output=True)
            return run.returncode, json.loads(run.stdout)
        _, plan = call("propose", label="Año ✓", root=str(self.root), edits={"a.txt": "ñ"})
        self.assertIn("a.txt", plan["say"])
        call("apply", plan_id=plan["result"]["plan_id"])
        _, last = call("latest", root=str(self.root))
        code, out = call("undo", record_id=last["result"])
        self.assertEqual((code, out["say"], self.tree()),
                         (0, "Naibalik ko na ang 1 file.", self.original))
        self.assertEqual(call("undo", record_id="nope")[0], 2)


if __name__ == "__main__":
    unittest.main()
