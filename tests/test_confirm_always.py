"""`confirm.reply` with `always`: "Always allow" in the confirmation window
turns the asking off from that moment, and only for the app that started the brain."""

import asyncio
import json

import pytest

from freefall.config import Config
from freefall.decide.fake import FakeDecider
from freefall.server.dispatch import WireGate
from freefall.server.session import Session


def reply(session, **data):
    event = {"type": "confirm.reply", "id": "e1", "session": None, "ts": 0, "data": {"confirm_id": "x1", **data}}
    return session.receive(json.dumps(event))


@pytest.mark.parametrize(
    "owner, data, still_asks",
    [
        (True, {"approved": True, "always": True}, False),
        (True, {"approved": True}, True),  # a plain yes changes nothing
        (True, {"approved": False, "always": True}, True),  # a no never loosens anything
        (False, {"approved": True, "always": True}, True),  # not the app that started the brain
        (True, {"approved": True, "always": "yes"}, True),  # only a real true counts
    ],
)
def test_always_turns_the_asking_off_for_the_owner_only(owner, data, still_asks):
    async def go():
        s = Session(Config(decider="fake"))
        try:
            s.mode = "background"
            s.owner = owner
            s.cmd_id = "c_test"
            gate = WireGate(s, FakeDecider({"risk": 0}))  # made before the reply, as in a running task
            assert gate.confirmations is True
            await reply(s, **data)
            return s.confirmations, gate.confirmations
        finally:
            s.tasks.close()

    assert asyncio.run(go()) == (still_asks, still_asks)
