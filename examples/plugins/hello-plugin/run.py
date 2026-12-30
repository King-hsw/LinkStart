#!/usr/bin/env python3
"""Link Start 外部动态插件示例。

将整个 `hello-plugin` 目录复制到 Link Start 的 `plugins/` 目录即可自动加载。
输入 `hi Link Start` 后回车即可复制生成结果。
"""

import json
import sys


def main() -> None:
    raw = sys.stdin.read().strip()
    if not raw:
        print(json.dumps({"items": []}))
        return

    req = json.loads(raw)
    if req.get("type") != "query":
        print(json.dumps({"items": []}))
        return

    text = req.get("input", "").strip()
    if not text:
        print(json.dumps({"items": []}))
        return

    greeting = f"Link Start! Hello, {text}!"
    response = {
        "items": [
            {
                "id": f"plugin.hello:{text}",
                "title": greeting,
                "subtitle": "Hello Echo 插件 · 回车复制到剪贴板",
                "keywords": ["hello", "hi"],
                "icon": {"Builtin": "calculator"},
                "action": {"CopyToClipboard": greeting},
                "score": 1800,
            }
        ]
    }
    print(json.dumps(response, ensure_ascii=False))


if __name__ == "__main__":
    main()
