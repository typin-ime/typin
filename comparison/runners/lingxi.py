"""靈犀注音：啟動它自己的 0c-server，只用標準輸入輸出傳按鍵，不連結也不複製它的程式。

用法：python lingxi.py <0c-server> <字典資料夾> <0c-neural> <選字模型資料夾> typing.tsv > lingxi.tsv
桌面版預設的整句神經選字是開的；學習關掉，前面的題目才不會影響後面的題目。
"""

import json
import os
import subprocess
import sys


def main():
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    server, data, worker, package, typing = map(os.path.abspath, sys.argv[1:6])
    process = subprocess.Popen([server, "-stdio", data], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                               encoding="utf-8", bufsize=1)

    def ask(request):
        process.stdin.write(json.dumps(request, ensure_ascii=False) + "\n")
        process.stdin.flush()
        reply = process.stdout.readline()
        if not reply:
            sys.exit(f"0c-server 停止了：{request}")
        reply = json.loads(reply)
        return reply.get("snapshot") or reply.get("Snapshot") or reply

    print(ask({
        "Layout": "standard", "SelectionKeys": "1234567890", "CtrlPunct": True, "ZhuyinErrorHint": True,
        "Evaluation": True, "Replay": True, "NoLearning": True,
        # 門檻是它的預設值；模糊音沒有開，所以用不到。逾時放到允許的上限，較慢的測試電腦才不會退回統計選字。
        "FuzzyEval": {"Policy": {"Margin": 6, "Short": 3, "PerExtra": 1, "NeuralExtra": 0},
                      "Model": {"Worker": worker, "Package": package, "Threads": 4, "Timeout": 100_000_000}},
    }), file=sys.stderr)

    def type_keys(keys):
        text = ""
        for key in [*keys, "Enter"]:
            last = ask({"type": "key", "key": key})
            text += last.get("commit") or ""
        return text, last

    with open(typing, encoding="utf-8") as f:
        for line in f:
            id, mode, before, keys = line.rstrip("\n").split("\t")
            ask({"type": "cancel"})
            # 換到新的欄位，清掉上一題留下的前文。
            ask({"type": "context", "context_enabled": True, "on": False})
            first = ""
            if mode == "after":
                first, last = type_keys(before)
                ask({"type": "context", "context_enabled": True, "on": True,
                     "context_id": last.get("context_id")})
            text, _ = type_keys(keys)
            print(id, mode, first, text, sep="\t")
    print(ask({"op": "why"}), file=sys.stderr)
    process.stdin.close()
    process.wait()


if __name__ == "__main__":
    main()
