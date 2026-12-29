"""Three trees of one screen, as the same plain nodes, and how they differ.

A node is what a locator or a check could ask for: a role, a name, a value,
whether it is enabled or chosen, and where it is. What has neither a name nor a
value is a box around others, and is left out, unless it is a text field. Which
box a node is in is not compared."""

import re

BUTTON, SELECTED, STATIC, IMAGE, DISABLED, HEADER = 1, 8, 64, 4, 256, 65536
TYPES = {2: "application", 4: "window", 7: "alert", 9: "button", 21: "navigation bar", 24: "toolbar", 40: "switch", 43: "image",
         48: "text", 49: "text field", 75: "cell", 32: "collection view", 26: "table", 46: "scroll view", 47: "scroll bar", 1: "other"}


def role(traits, cls, field):
    if field or "TextField" in cls:
        return "text field"
    if "Switch" in cls or traits >> 53 & 1:
        return "switch"
    if cls.endswith("_UIFloatingBarContainerView"):  # named "Toolbar" since iOS 27
        return "toolbar"
    for bit, name in ((BUTTON, "button"), (IMAGE, "image"), (STATIC, "text"), (HEADER, "text")):
        # Apple calls the box around a table's heading "other", though it is a header.
        if traits & bit and not (bit == HEADER and "HeaderFooterView" in cls):
            return name
    return "other"


def text(v):
    return "" if v is None else str(v)


def flat(tree, read):
    out = []

    def walk(n):
        got = read(n)
        if got and (got["name"] or got["value"] or got["role"] == "text field") and got["role"] not in ("application", "window"):
            out.append(got)
        for c in n["children"]:
            walk(c)
    walk(tree)
    return out


def public(n):
    if "traits" not in n or not n["element"]:
        return None
    t = n["traits"]
    return {"role": role(t, n["class"], n["field"]), "name": text(n["label"]), "value": text(n["value"]) or text(n["placeholder"]),
            "enabled": not t & DISABLED, "selected": bool(t & SELECTED), "frame": n["frame"]}


def snapshot(n):
    a = n["attributes"]
    t = int(a.get("2004") or 0)
    frame = [float(x) for x in re.findall(r"[xywh]:(-?[\d.]+)", str(a.get("2003")))]
    if a.get("5004") == "UIApplication":
        return None
    return {"role": role(t, text(a.get("5003")) + text(a.get("5004")), False), "name": text(a.get("2001")), "value": text(a.get("2006")),
            "enabled": not t & DISABLED, "selected": bool(t & SELECTED), "frame": frame}


def host(n):
    kind = TYPES.get(n["elementType"], str(n["elementType"]))
    return {"role": kind, "name": text(n.get("label")), "value": text(n.get("value")) or text(n.get("placeholderValue")),
            "enabled": bool(n["enabled"]), "selected": bool(n["selected"]), "frame": n["frame"]}


def differ(ours, theirs):
    """What is in only one of them, and what is in both but not alike."""
    left, only, unlike = list(theirs), [], []
    for a in ours:
        near = [b for b in left if b["name"] == a["name"] and all(abs(x - y) <= 1 for x, y in zip(a["frame"], b["frame"]))]
        same = [b for b in near if b["role"] == a["role"]] or near
        if not same:
            only.append(a)
            continue
        left.remove(same[0])
        off = {k: [a[k], same[0][k]] for k in ("role", "value", "enabled", "selected") if a[k] != same[0][k]}
        if off:
            unlike.append({"name": a["name"], **off})
    return {"only_ours": only, "only_theirs": left, "unlike": unlike}
