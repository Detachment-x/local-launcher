#!/usr/bin/env python3
"""Calculator example plugin (pure local, no network).

Protocol: reads one JSON request on stdin:
  {"trigger": "calc", "args": "6+6", "input": "calc 6+6", ...}
Prints one JSON array of result rows on stdout.
Only the Python standard library is used. Expressions are evaluated
with ast, never with eval() on raw input.
"""
import ast
import json
import math
import operator
import sys

ALLOWED_BINOPS = {
    ast.Add: operator.add,
    ast.Sub: operator.sub,
    ast.Mult: operator.mul,
    ast.Div: operator.truediv,
    ast.Mod: operator.mod,
    ast.Pow: operator.pow,
    ast.FloorDiv: operator.floordiv,
}

ALLOWED_FUNCS = {
    "sqrt": math.sqrt,
    "sin": math.sin,
    "cos": math.cos,
    "tan": math.tan,
    "log": math.log,
    "abs": abs,
    "round": round,
}

ALLOWED_NAMES = {"pi": math.pi, "e": math.e}


def safe_eval(node):
    if isinstance(node, ast.Expression):
        return safe_eval(node.body)
    if isinstance(node, ast.Constant) and isinstance(node.value, (int, float)):
        return node.value
    if isinstance(node, ast.BinOp) and type(node.op) in ALLOWED_BINOPS:
        return ALLOWED_BINOPS[type(node.op)](
            safe_eval(node.left), safe_eval(node.right)
        )
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.USub, ast.UAdd)):
        value = safe_eval(node.operand)
        return -value if isinstance(node.op, ast.USub) else value
    if isinstance(node, ast.Call) and isinstance(node.func, ast.Name):
        func = ALLOWED_FUNCS.get(node.func.id)
        if func is None or len(node.args) != 1 or node.keywords:
            raise ValueError("unsupported function")
        return func(safe_eval(node.args[0]))
    if isinstance(node, ast.Name) and node.id in ALLOWED_NAMES:
        return ALLOWED_NAMES[node.id]
    raise ValueError("unsupported expression")


def main():
    request = json.load(sys.stdin)
    expr = (request.get("args") or "").strip()
    if not expr:
        rows = [{
            "title": "计算器：输入算式",
            "subtitle": "用法：calc 6+6",
            "kind": "single",
            "action": {"type": "no_action"},
        }]
        print(json.dumps(rows))
        return
    try:
        tree = ast.parse(expr, mode="eval")
        value = safe_eval(tree)
        text = f"{value:,}" if isinstance(value, (int, float)) else str(value)
        rows = [{
            "title": text,
            "subtitle": expr,
            "kind": "calc",
            "action": {"type": "copy_text", "text": str(value)},
        }]
    except Exception as exc:  # noqa: BLE001 - show the error, don't crash
        rows = [{
            "title": "算式无法计算",
            "subtitle": str(exc),
            "kind": "single",
            "action": {"type": "no_action"},
        }]
    print(json.dumps(rows))


if __name__ == "__main__":
    main()
