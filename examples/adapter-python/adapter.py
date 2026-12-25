#!/usr/bin/env python3
"""A Fabula adapter in one file, with nothing but Python: it reads lines of JSON from a file.

Copy it and change `streams`, `read` and `normalize`. Hold it against the contract with `fabula test-adapter <source>`.
Standard output is for messages only; print what you want to log to standard error.
"""

import json
import sys

INFO = {
    "kind": "lines",
    "title": "Lines of JSON",
    "summary": "One record a line, each with an id, a name and a stage",
    # Raise it when `normalize` changes: stored items are then parsed again.
    "document_version": 1,
    "config_schema": {"type": "object", "required": ["file"], "properties": {"file": {"type": "string"}}},
    "secrets": [],
}


def say(message_type, **fields):
    print(json.dumps({"type": message_type, **fields}), flush=True)


def fail(error_class, message):
    say("error", **{"class": error_class, "message": message})


class Lines:
    def __init__(self, config, secrets):
        self.path = config["file"]

    def check(self):
        try:
            with open(self.path):
                return [{"what": f"open {self.path}", "ok": True}]
        except OSError as error:
            return [{"what": f"open {self.path}", "ok": False, "fix": str(error)}]

    def streams(self):
        return [{"name": "records", "changes": True}]

    def read(self, ask):
        # The cursor is ours to choose: here, how many lines were read.
        start = ask.get("cursor") or 0
        with open(self.path) as lines:
            for number, line in enumerate(lines):
                if number < start:
                    continue
                record = json.loads(line)
                say("item", id=str(record["id"]), json=record)
                say("checkpoint", cursor=number + 1)
        # True only when nothing was left out: what was not given is taken as deleted.
        say("done", everything=ask["mode"] == "full")

    def normalize(self, stream, item_id, raw):
        record = json.loads(raw)
        return {
            "kind": "record",
            "channel": "crm",
            "title": record["name"],
            "fields": {"stage": record["stage"]},
            "parties": [{"organisation": {"name": record["name"], "keys": [{"kind": "domain", "value": record["domain"]}]}}],
        }


def main():
    adapter = None
    for line in sys.stdin:
        ask = json.loads(line)
        kind = ask["type"]
        try:
            if kind == "info":
                say("info", **INFO)
            elif kind == "start":
                adapter = Lines(ask["config"], ask.get("secrets", {}))
                say("ready")
            elif kind == "check":
                say("checks", checks=adapter.check())
            elif kind == "streams":
                say("streams", streams=adapter.streams())
            elif kind == "read":
                adapter.read(ask)
            elif kind == "normalize":
                say("document", document=adapter.normalize(ask["stream"], ask["id"], ask["raw"]))
            else:
                fail("permanent", f"no operation {kind}")
        except OSError as error:
            fail("transient", str(error))
        except (KeyError, ValueError) as error:
            fail("permanent", f"{type(error).__name__}: {error}")


if __name__ == "__main__":
    main()
