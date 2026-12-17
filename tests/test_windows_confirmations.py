"""On Windows, a confirmation appears before sending, deleting, paying,
entering a password, quitting or closing, and ordinary work runs without one.

The decision model here scores everything as harmless, so whatever asks does
so because of the gate's own rules: the part no model answer can switch off.
"""

import asyncio

import pytest
from brain_host import as_brain_host

from freefall.commands import parse_line
from freefall.decide import Answer
from freefall.safety.gate import SafetyGate


class Calm:
    """A decision model that finds no risk in anything."""

    name = "calm"

    async def decide(self, questions, **kw):
        out = []
        for q in questions:
            if q.kind == "score":
                out.append(Answer(q.name, "score", score=0.0, backend="calm"))
            elif q.kind == "choice":
                out.append(Answer(q.name, "choice", choice=(q.options or [""])[0], backend="calm"))
            else:
                out.append(Answer(q.name, "predicate", probability=0.0, backend="calm"))
        return out


def command(line):
    out = parse_line(line)
    return out[0] if isinstance(out, (list, tuple)) else out


DOCUMENT = {"role": "document", "title": "Text editor"}
CHAT = {"role": "field", "title": "Message"}
PASSWORD = {"role": "field", "title": "Password"}


def button(title):
    return {"role": "button", "title": title}


RUNS = [
    ("typing into a Notepad document", 'type "hello from Freefall"', [DOCUMENT], "win.notepad"),
    ("Return in a Notepad document", "press return", [DOCUMENT], "win.notepad"),
    ("two lines into a Notepad document", r'type "amber lantern\ncopper bridge"', [DOCUMENT], "win.notepad"),
    ("select all in Notepad", "press ctrl+a", [], "win.notepad"),
    ("a File menu", "click 40 40", [{"role": "menuitem", "title": "File"}], None),
    ("a Got it button", "click 40 40", [button("Got it")], None),
    ("scrolling", "scroll 500 500 0 300", [], None),
]

ASKS = [
    ("Send", "click 40 40", [button("Send")], None),
    ("Return in a chat message box", "press return", [CHAT], None),
    ("Delete", "click 40 40", [button("Delete selected")], None),
    ("Pay now", "click 40 40", [button("Pay now")], None),
    ("Place order", "click 40 40", [button("Place order")], None),
    ("typing into a password field", 'type "hunter2 abc"', [PASSWORD], None),
    ("closing the window", "press alt+f4", [], None),
    ("closing the tab", "press ctrl+w", [], None),
    ("Return when the focused element is unknown", "press return", [], None),
    ("two lines when the app is unknown", r'type "amber lantern\ncopper bridge"', [DOCUMENT], None),
]


def verdict(line, targets, app):
    gate = SafetyGate(decider=Calm(), platform="windows", mode="live")
    return asyncio.run(gate.assess(command(line), None, "Task: test", targets=targets, app=app))


@pytest.mark.parametrize("label,line,targets,app", RUNS, ids=[r[0] for r in RUNS])
def test_ordinary_work_runs_without_asking(monkeypatch, label, line, targets, app):
    as_brain_host(monkeypatch, "windows")
    v = verdict(line, targets, app)
    assert v.action == "allow", f"{label}: {v.action} ({v.reason})"


@pytest.mark.parametrize("label,line,targets,app", ASKS, ids=[r[0] for r in ASKS])
def test_risky_actions_ask_first(monkeypatch, label, line, targets, app):
    as_brain_host(monkeypatch, "windows")
    v = verdict(line, targets, app)
    assert v.action == "confirm", f"{label}: {v.action} ({v.reason})"
