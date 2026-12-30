"""Splits the losses of `openut motion eval` by what may explain the errors.

Reads the text or JSON of `--losses`, or the JSON Lines of `--dense
--intervals`. Prints distances, times and counts only, never a position.
See docs/design/unlearned-posture.md, 5.8 and 8.
"""

import argparse
import json
import statistics
import sys

HEADING = "喪失ごとの値"
# The columns of the text, in the order of src/motion_eval/losses/report.rs.
FIXED = [
    "night", "tracker", "part", "start_s", "length_s", "end", "others0",
    "others1", "others2", "low", "sit", "stand", "unknown", "hmd_lost_s",
    "fast", "turned_deg", "yaw_deg", "tilt_deg", "far", "next_loss_s", "hold",
]
EACH = ["recover", "ridge_s", "joint_s", "still_s", "ood_s", "stop_s"]
SAME_CM = 2.0
CAUSE_CM = 5.0


def number(text):
    return None if text in ("-", "null", None) else float(text)


def band(value, edges, unit):
    """The half-open band of `value`, such as `20-50cm`."""
    if value is None:
        return "?"
    low = None
    for edge in edges:
        if value < edge:
            return f"<{edge}{unit}" if low is None else f"{low}-{edge}{unit}"
        low = edge
    return f">={low}{unit}"


def loss(night, part, start, length, others, low, fast, turned, hold, variants):
    """One recovered loss. `others` and `low` are seconds of the loss."""
    names = ["0", "1", "2+"]
    return {
        "label": f"{night}:{start:.0f}s {part}",
        "hold": hold,
        "errors": {name: v["recover"] for name, v in variants.items()},
        "used": {
            name: max(EACH[1:], key=lambda k: v[k])[:-2]
            for name, v in variants.items()
        },
        "splits": {
            "固定の差": band(hold, [20, 50], "cm"),
            "長さ": band(length, [20, 60], "s"),
            "直前の速さ": "1m/s超" if fast else "1m/s以下",
            "ほかの喪失": names[max(range(3), key=lambda i: others[i])] + "台",
            "姿勢": "low" if low > length / 2 else "low以外",
            "向きの変化": band(turned, [45, 90], "deg"),
            "部位": part,
        },
    }


def from_text(text):
    lines = text.splitlines()
    names = [
        line.split()[0].removeprefix("variant=")
        for line in lines
        if line.startswith("variant=")
    ]
    at = next((i for i, line in enumerate(lines) if line.startswith(HEADING)), None)
    if at is None:
        raise ValueError(f"「{HEADING}」の表がありません")
    for line in lines[at + 2:]:
        if not line:
            break
        cells = line.replace(" / ", "/").split(" ")
        if len(cells) != len(FIXED) + len(EACH) * len(names):
            raise ValueError(f"欄の数が合いません: {len(cells)}")
        row = dict(zip(FIXED, cells))
        rest = [number(c) for c in cells[len(FIXED):]]
        variants = {
            name: dict(zip(EACH, rest[i * len(EACH):]))
            for i, name in enumerate(names)
        }
        if row["end"] != "recovered" or row["far"] != "false" or row["part"] == "unknown":
            continue
        yield loss(
            row["night"], row["part"], float(row["start_s"]), float(row["length_s"]),
            [float(row[f"others{i}"]) for i in range(3)], float(row["low"]),
            row["fast"] == "true", number(row["turned_deg"]), number(row["hold"]), variants,
        )


def from_json(report):
    for row in report["losses"]:
        if row["end"] != "recovered" or row["far"] is not False or row["part"] == "unknown":
            continue
        variants = {
            name: {"recover": v["recover_cm"], **{k: v[k] for k in EACH[1:]}}
            for name, v in row["variants"].items()
        }
        others = row["others_s"]
        yield loss(
            row["night"], row["part"], row["start_s"], row["length_s"],
            [others["zero"], others["one"], others["two_or_more"]],
            row["posture_s"]["low"], row["fast"], row["turned_deg"], row["hold_cm"], variants,
        )


def from_intervals(text):
    for line in text.splitlines():
        row = json.loads(line)
        if "hold" not in row:  # the last line of fit_watch counts re-fits
            continue
        hold = row["hold"]["end_cm"]
        if row["motion"] == "still" or row["part"] == "unknown":
            continue
        yield {
            "label": f"{row['night']}:{row['start_s']:.0f}s {row['part']}",
            "hold": hold,
            "errors": {name: v["end_cm"] for name, v in row["variants"].items()},
            "used": {},
            "splits": {
                "固定の差": band(hold, [20, 50], "cm"),
                "長さ": band(row["length_s"], [20, 60], "s"),
                "novel": row["novel"],
                "姿勢": row["posture"],
                "隠し方": row["set"],
                "部位": row["part"],
            },
        }


def read(text):
    if text.lstrip().startswith("{"):
        try:
            whole = json.loads(text)
        except json.JSONDecodeError:
            return list(from_intervals(text))
        return list(from_json(whole) if "losses" in whole else from_intervals(text))
    return list(from_text(text))


def least_weight(hold, error, ridge):
    """The least share of the held position that explains `error`.

    |w·H + (1−w)·R| ≤ w|H| + (1−w)|R|, so w ≥ (E − R) / (H − R).
    """
    if None in (hold, error, ridge) or hold <= ridge or error <= ridge:
        return None
    return min(1.0, (error - ridge) / (hold - ridge))


def median(values):
    values = [v for v in values if v is not None]
    return f"{statistics.median(values):.1f}" if values else "-"


def compare(rows, name, base):
    pairs = [(r["errors"][name], r["errors"][base]) for r in rows]
    pairs = [(a, b) for a, b in pairs if a is not None and b is not None]
    better = sum(a <= b - SAME_CM for a, b in pairs)
    worse = sum(a >= b + SAME_CM for a, b in pairs)
    return f"{median([a for a, _ in pairs])} ({better}/{worse})"


def tables(rows, base, out):
    names = list(rows[0]["errors"])
    print("中央値（cm）。括弧は、" + base + f" より {SAME_CM:g} cm 以上良い回数/悪い回数。", file=out)
    print("分け方\t区分\t回数\t固定\t" + "\t".join(names), file=out)
    for split in ["すべて", *rows[0]["splits"]]:
        groups = {}
        for row in rows:
            groups.setdefault(row["splits"].get(split, "-"), []).append(row)
        for group, members in sorted(groups.items()):
            cells = [compare(members, name, base) for name in names]
            print(
                split, group, len(members), median([r["hold"] for r in members]), *cells,
                sep="\t", file=out,
            )


def causes(rows, base, check, pure, out):
    """Why `check` is worse than `base`, from what the ridge alone does."""
    names = list(rows[0]["errors"])
    if check not in names:
        print(f"\n方式 {check} がないので、悪くなった回は調べません", file=out)
        return
    worse = [
        r for r in rows
        if None not in (r["errors"][base], r["errors"][check])
        and r["errors"][check] >= r["errors"][base] + CAUSE_CM
    ]
    print(f"\n{check} が {base} より {CAUSE_CM:g} cm 以上悪い回: {len(worse)}", file=out)
    if pure in names:
        hold = sum(r["errors"][pure] < r["errors"][base] + CAUSE_CM for r in worse)
        print(
            f"{pure} は悪くない（p_L の重み）: {hold}、"
            f"{pure} も悪い（範囲の外のリッジ回帰）: {len(worse) - hold}", file=out,
        )
    else:
        print(
            f"方式 {pure} がないので、原因は分けません。重みの下限は、{base} が"
            f"リッジ回帰をいちばん長く使った回だけ、{base} の誤差で計算します", file=out,
        )
    print("回\t固定\t" + "\t".join(names) + f"\t{base} でいちばん長く使ったもの\tp_L の重みの下限", file=out)
    for row in worse:
        errors = row["errors"]
        used = row["used"].get(base, "-")
        ridge = errors[pure] if pure in names else errors[base] if used == "ridge" else None
        weight = least_weight(row["hold"], errors[check], ridge)
        print(
            row["label"], row["hold"], *(errors[n] for n in names),
            used, "-" if weight is None else f"{weight:.2f}",
            sep="\t", file=out,
        )


def self_test():
    assert [band(v, [20, 50], "cm") for v in (19.9, 20, 50)] == ["<20cm", "20-50cm", ">=50cm"]
    assert abs(least_weight(113.0, 51.0, 7.6) - 0.4118) < 1e-4
    assert least_weight(5.0, 9.0, 7.0) is None and least_weight(90.0, 6.0, 7.0) is None
    fixed = "2 B / 2 foot 983.0 19.6 recovered 0.0 19.6 0.0 19.6 0.0 0.0 0.0 0.0 true 69.0 1.5 0.9 false 60.0 90.0"
    each = " 10.0 17.7 0.0 0.4 1.6 0.0 50.0 19.3 0.0 0.4 0.0 0.0 11.0 19.3 0.0 0.4 0.0 0.0"
    far = fixed.replace("0.9 false", "0.9 true")
    text = f"題\nvariant=a x\nvariant=b x\nvariant=p x\n\n{HEADING}（10 秒）\n欄\n{fixed}{each}\n{far}{each}\n\n"
    rows = read(text)
    assert len(rows) == 1 and rows[0]["errors"] == {"a": 10.0, "b": 50.0, "p": 11.0}
    assert rows[0]["splits"]["ほかの喪失"] == "1台" and rows[0]["splits"]["姿勢"] == "low"
    assert rows[0]["used"]["a"] == "ridge" and compare(rows, "b", "a") == "50.0 (0/1)"
    variants = {
        n: {"recover_cm": e, "ridge_s": 9.0, "joint_s": 0.0, "still_s": 1.0, "ood_s": 0.0, "stop_s": 0.0}
        for n, e in (("a", 10.0), ("b", 50.0), ("p", 11.0))
    }
    row = {
        "night": 2, "part": "foot", "start_s": 983.0, "length_s": 19.6, "end": "recovered",
        "far": False, "others_s": {"zero": 0.0, "one": 19.6, "two_or_more": 0.0},
        "posture_s": {"low": 19.6}, "fast": True, "turned_deg": 69.0, "hold_cm": 90.0,
        "variants": variants,
    }
    assert read(json.dumps({"losses": [row]}))[0] == rows[0]
    interval = {
        "night": 1, "start_s": 5.0, "length_s": 10.0, "motion": "dynamic", "part": "foot",
        "novel": "out", "posture": "low", "set": "one", "hold": {"end_cm": 60.0},
        "variants": {"a": {"end_cm": 5.0}},
    }
    lines = "\n".join(map(json.dumps, [interval, {**interval, "motion": "still"}, {"type": "fit"}]))
    assert [r["splits"]["固定の差"] for r in read(lines)] == [">=50cm"]
    assert len(read(json.dumps(interval))) == 1
    print("self-test ok")


def main():
    parser = argparse.ArgumentParser(description="喪失の評価の出力を、場面ごとに分けて集計する")
    parser.add_argument("paths", nargs="*", help="--losses の出力か、--dense --intervals の出力")
    parser.add_argument("--base", default="s1f", help="くらべる基準の方式（既定 s1f）")
    parser.add_argument("--check", default="lev", help="原因を調べる方式（既定 lev）")
    parser.add_argument("--pure", default="pure", help="リッジ回帰だけの方式（既定 pure）")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return
    if not args.paths:
        parser.error("ファイルを指定してください")
    for path in args.paths:
        with open(path, "rb") as file:
            data = file.read()
        # PowerShell redirects to UTF-16.
        wide = data.startswith((b"\xff\xfe", b"\xfe\xff"))
        rows = read(data.decode("utf-16" if wide else "utf-8-sig"))
        if not rows:
            sys.exit(f"{path}: 集計できる喪失がありません")
        if args.base not in rows[0]["errors"]:
            sys.exit(f"{path}: 方式 {args.base} がありません（{'、'.join(rows[0]['errors'])}）")
        tables(rows, args.base, sys.stdout)
        causes(rows, args.base, args.check, args.pure, sys.stdout)


if __name__ == "__main__":
    main()
