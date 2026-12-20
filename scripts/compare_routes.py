"""静态比对 Spring 控制器与 Axum 路由的 HTTP 方法和路径。"""
import argparse
from pathlib import Path
import re


def normalize(path):
    return re.sub(r"\{[^}]+\}", "{}", path.rstrip("/"))


def spring(root):
    for file in root.rglob("*Controller.java"):
        source = file.read_text(encoding="utf-8")
        prefix = re.search(r'@RequestMapping\("([^"]+)"\)', source)
        for match in re.finditer(
            r'@(Get|Post|Put|Delete|Patch)Mapping\b(?:\((?:value\s*=\s*)?"([^"]*)")?', source
        ):
            path = (prefix[1] if prefix else "") + (match[2] or "")
            if path.startswith("/api/"):
                yield match[1].upper(), normalize(path)


def axum(root):
    for file in root.rglob("*.rs"):
        source = file.read_text(encoding="utf-8")
        for match in re.finditer(r'\.route\(\s*"(/api/[^"]+)",\s*', source):
            rest = source[match.end():]
            # 路由中允许嵌套方法及提取器限制，匹配最外层右括号。
            depth = 1
            for i, char in enumerate(rest):
                depth += (char == "(") - (char == ")")
                if not depth:
                    break
            for method in re.findall(r"\b(get|post|put|delete|patch)\(", rest[:i]):
                yield method.upper(), normalize(match[1])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path, nargs="?", default=Path("../MyDataDev"))
    args = parser.parse_args()
    original = set(spring(args.baseline / "backend/src/main/java"))
    target = set(axum(Path(__file__).resolve().parents[1] / "crates/zql-server/src"))
    if not original or not target:
        parser.error("未找到控制器或路由，请检查两个仓库的位置。")
    print(f"原版 {len(original)}，同方法同路径 {len(original & target)}，缺失 {len(original - target)}")
    for method, path in sorted(original - target, key=lambda pair: pair[::-1]):
        print(method, path)
