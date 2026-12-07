#!/usr/bin/env python3
"""Notes example plugin (pure local, no network).

Usage (args after the trigger word `note`):
  note add <text>   - append a short note
  note list         - list notes (also the default with no args)
  note clear        - delete all notes

Notes are stored only in the plugin's own data dir, which the core
passes in the request as `data_dir`. Nothing is uploaded anywhere.
"""
import json
import os
import sys


def load_notes(path):
    if not os.path.exists(path):
        return []
    with open(path, "r", encoding="utf-8") as f:
        try:
            data = json.load(f)
        except json.JSONDecodeError:
            return []
    return data if isinstance(data, list) else []


def save_notes(path, notes):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        json.dump(notes, f, ensure_ascii=False, indent=2)


def row(text, index):
    return {
        "title": text,
        "subtitle": f"第 {index + 1} 条",
        "kind": "note",
        "action": {"type": "copy_text", "text": text},
    }


def main():
    request = json.load(sys.stdin)
    args = (request.get("args") or "").strip()
    store = os.path.join(request.get("data_dir", "."), "notes.json")

    if args.startswith("add "):
        text = args[4:].strip()
        if not text:
            rows = [{"title": "内容为空，未保存",
                     "subtitle": "用法：note add 要记的内容",
                     "kind": "single", "action": {"type": "no_action"}}]
        else:
            notes = load_notes(store)
            notes.append(text)
            save_notes(store, notes)
            rows = [{"title": "已记下",
                     "subtitle": text,
                     "kind": "single",
                     "action": {"type": "copy_text", "text": text}}]
    elif args == "clear":
        save_notes(store, [])
        rows = [{"title": "已清空全部记事",
                 "subtitle": "",
                 "kind": "single", "action": {"type": "no_action"}}]
    else:  # list, or no args
        notes = load_notes(store)
        if not notes:
            rows = [{"title": "还没有记事",
                     "subtitle": "用法：note add 要记的内容",
                     "kind": "single", "action": {"type": "no_action"}}]
        else:
            rows = [row(t, i) for i, t in enumerate(notes)]
    print(json.dumps(rows))


if __name__ == "__main__":
    main()
