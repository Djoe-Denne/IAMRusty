"""Formal Layer-1 schema subtyping and Layer-2 QF_IDL refinement prover for Web-backend contracts."""

from __future__ import annotations

import argparse
import copy
from datetime import datetime
import json
from pathlib import Path
import re
import sys
from typing import Any
from urllib.parse import urlparse, parse_qs


MAX_SAFE_JS_INTEGER = (1 << 53) - 1
UUID_RE = re.compile(r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$", re.IGNORECASE)
NIL_UUID = "00000000-0000-0000-0000-000000000000"
BASE64URL_43_RE = re.compile(r"^[A-Za-z0-9_-]{43}$")
SESSION_ENVELOPE_98_RE = re.compile(r"^[A-Za-z0-9_-]{97}[AQgw]$")
RETURN_ROUTES = frozenset({"/", "/status", "/status/", "/account/settings"})
PROJECT_RETURN_RE = re.compile(r"^/projects/[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$")

FORMAT_IMPLIED_LENGTHS: dict[str, tuple[int, int | None]] = {
    "uuid": (36, 36),
    "non_nil_uuid": (36, 36),
    "base64url-43": (43, 43),
    "session-envelope-98": (98, 98),
    "date-time": (20, None),
    "https-url": (8, None),
    "otpauth-totp": (20, None),
    "return-route": (1, 64),
    "trimmed-noncontrol": (0, None),
}

SAMPLE_BY_FORMAT: dict[str, str] = {
    "uuid": NIL_UUID,
    "non_nil_uuid": "33e779e7-9fc6-4d02-84b5-ade278029d2f",
    "base64url-43": "A" * 43,
    "session-envelope-98": ("B" * 97) + "A",
    "date-time": "2026-12-19T12:00:00Z",
    "https-url": "https://idp.example.invalid/authorize",
    "otpauth-totp": (
        "otpauth://totp/oodhive:Camille?secret="
        + ("A" * 32)
        + "&issuer=oodhive&algorithm=SHA1&digits=6&period=30"
    ),
    "return-route": "/status",
    "trimmed-noncontrol": "valid-text",
}


class ContractProofError(Exception):
    """Raised when a schema inclusion, refinement implication, or transcript check fails."""


def resolve_schema(schema: dict[str, Any], definitions: dict[str, Any]) -> dict[str, Any]:
    """Recursively inline local #/definitions/* references."""
    if "$ref" in schema:
        ref = schema["$ref"]
        prefix = "#/definitions/"
        if not isinstance(ref, str) or not ref.startswith(prefix):
            raise ContractProofError(f"Unsupported $ref: {ref!r}")
        name = ref[len(prefix):]
        if name not in definitions:
            raise ContractProofError(f"Missing schema definition: {name!r}")
        return resolve_schema(definitions[name], definitions)
    resolved: dict[str, Any] = {}
    for key, value in schema.items():
        if key in ("oneOf", "anyOf") and isinstance(value, list):
            resolved[key] = [resolve_schema(branch, definitions) for branch in value]
        elif key == "properties" and isinstance(value, dict):
            resolved[key] = {prop: resolve_schema(sub, definitions) for prop, sub in value.items()}
        elif key == "items" and isinstance(value, dict):
            resolved[key] = resolve_schema(value, definitions)
        elif key == "additionalProperties" and isinstance(value, dict):
            resolved[key] = resolve_schema(value, definitions)
        else:
            resolved[key] = copy.deepcopy(value)
    return resolved


def _finite_values(schema: dict[str, Any]) -> list[Any] | None:
    if "const" in schema:
        return [schema["const"]]
    if "enum" in schema:
        return list(schema["enum"])
    if schema.get("type") == "boolean":
        return [True, False]
    if schema.get("type") == "null":
        return [None]
    return None


def expand_dnf_atoms(schema: dict[str, Any]) -> list[dict[str, Any]]:
    """Expand unions and finite discriminant fields into DNF object/value atoms."""
    for union_key in ("oneOf", "anyOf"):
        if union_key in schema:
            atoms: list[dict[str, Any]] = []
            for branch in schema[union_key]:
                atoms.extend(expand_dnf_atoms(branch))
            return atoms
    if schema.get("type") != "object":
        values = _finite_values(schema)
        if values is not None and len(values) > 1:
            return [{"const": val} for val in values]
        return [schema]

    props = schema.get("properties", {})
    required = set(schema.get("required", ()))
    branches = [copy.deepcopy(schema)]
    for prop_name, prop_schema in props.items():
        if prop_name not in required:
            continue
        sub_atoms = expand_dnf_atoms(prop_schema)
        if len(sub_atoms) <= 1 or len(branches) * len(sub_atoms) > 64:
            continue
        next_branches: list[dict[str, Any]] = []
        for current in branches:
            for sub in sub_atoms:
                clone = copy.deepcopy(current)
                clone["properties"][prop_name] = sub
                next_branches.append(clone)
        branches = next_branches
    return branches


def sample_value(schema: dict[str, Any]) -> Any:
    """Construct a concrete witness value inhabiting a normalized schema."""
    for union_key in ("oneOf", "anyOf"):
        if union_key in schema:
            return sample_value(schema[union_key][0])
    if "const" in schema:
        return schema["const"]
    if "enum" in schema:
        return schema["enum"][0]
    kind = schema.get("type")
    if kind == "null":
        return None
    if kind == "boolean":
        return True
    if kind == "integer":
        low = schema.get("minimum", 0)
        high = schema.get("maximum", low)
        return min(max(low, 1), high) if low <= high else low
    if kind == "string":
        fmt = schema.get("format")
        if fmt in SAMPLE_BY_FORMAT:
            candidate = SAMPLE_BY_FORMAT[fmt]
            max_len = schema.get("maxLength")
            if max_len is not None and len(candidate) > max_len:
                return "a" * max_len
            return candidate
        min_len = max(schema.get("minLength", 0), 1)
        return "a" * min_len
    if kind == "array":
        count = max(schema.get("minItems", 0), 1)
        item = sample_value(schema.get("items", {"type": "string"}))
        return [item] if schema.get("uniqueItems") else [item for _ in range(count)]
    if kind == "object":
        result: dict[str, Any] = {}
        props = schema.get("properties", {})
        for key in schema.get("required", ()):
            result[key] = sample_value(props.get(key, {"type": "string"}))
        return result
    return "<unknown>"


def _format_is_subtype(sub_fmt: str | None, sup_fmt: str | None) -> bool:
    if sup_fmt is None:
        return True
    if sub_fmt is None:
        return False
    if sub_fmt == sup_fmt:
        return True
    return (sub_fmt, sup_fmt) == ("non_nil_uuid", "uuid")


def _effective_string_bounds(schema: dict[str, Any]) -> tuple[int, int | None, int | None]:
    fmt = schema.get("format")
    fmt_min, fmt_max = FORMAT_IMPLIED_LENGTHS.get(fmt, (0, None)) if fmt else (0, None)
    min_len = max(schema.get("minLength", 0), fmt_min)
    max_bytes = schema.get("maxUtf8Bytes")
    candidates = [bound for bound in (schema.get("maxLength"), fmt_max, max_bytes) if bound is not None]
    max_len = min(candidates) if candidates else None
    return min_len, max_len, max_bytes


def validate_concrete_value(value: Any, schema: dict[str, Any]) -> bool:
    """Evaluate exact membership of a JSON value in a resolved schema."""
    for union_key in ("oneOf", "anyOf"):
        if union_key in schema:
            return any(validate_concrete_value(value, branch) for branch in schema[union_key])
    if "const" in schema:
        return type(value) is type(schema["const"]) and value == schema["const"]
    if "enum" in schema:
        return any(type(value) is type(item) and value == item for item in schema["enum"])
    kind = schema.get("type")
    if kind == "null":
        return value is None
    if kind == "boolean":
        return isinstance(value, bool)
    if kind == "integer":
        if isinstance(value, bool) or not isinstance(value, int):
            return False
        if "minimum" in schema and value < schema["minimum"]:
            return False
        if "maximum" in schema and value > schema["maximum"]:
            return False
        return True
    if kind == "string":
        return _validate_concrete_string(value, schema)
    if kind == "array":
        if not isinstance(value, list):
            return False
        if "minItems" in schema and len(value) < schema["minItems"]:
            return False
        if schema.get("uniqueItems") and len({json.dumps(v, sort_keys=True) for v in value}) != len(value):
            return False
        item_schema = schema.get("items")
        return True if item_schema is None else all(validate_concrete_value(v, item_schema) for v in value)
    if kind == "object":
        if not isinstance(value, dict):
            return False
        required = set(schema.get("required", ()))
        if not required.issubset(value.keys()):
            return False
        props = schema.get("properties", {})
        additional = schema.get("additionalProperties", True)
        for key, prop_val in value.items():
            if key in props:
                if not validate_concrete_value(prop_val, props[key]):
                    return False
            elif additional is False:
                return False
            elif isinstance(additional, dict) and not validate_concrete_value(prop_val, additional):
                return False
        return True
    return True


def _validate_concrete_string(value: Any, schema: dict[str, Any]) -> bool:
    if not isinstance(value, str):
        return False
    if "minLength" in schema and len(value) < schema["minLength"]:
        return False
    if "maxLength" in schema and len(value) > schema["maxLength"]:
        return False
    if "maxUtf8Bytes" in schema and len(value.encode("utf-8")) > schema["maxUtf8Bytes"]:
        return False
    fmt = schema.get("format")
    if fmt is None:
        return True
    if fmt == "uuid":
        return bool(UUID_RE.fullmatch(value))
    if fmt == "non_nil_uuid":
        return bool(UUID_RE.fullmatch(value)) and value.lower() != NIL_UUID
    if fmt == "base64url-43":
        return bool(BASE64URL_43_RE.fullmatch(value))
    if fmt == "session-envelope-98":
        return bool(SESSION_ENVELOPE_98_RE.fullmatch(value))
    if fmt == "date-time":
        try:
            datetime.fromisoformat(value.replace("Z", "+00:00"))
            return True
        except ValueError:
            return False
    if fmt == "https-url":
        parsed = urlparse(value)
        return (
            parsed.scheme == "https"
            and bool(parsed.netloc)
            and not parsed.username
            and not parsed.password
            and not parsed.fragment
        )
    if fmt == "return-route":
        return value in RETURN_ROUTES or bool(PROJECT_RETURN_RE.fullmatch(value))
    if fmt == "trimmed-noncontrol":
        return value.strip() == value and not any(ord(ch) < 32 or 127 <= ord(ch) <= 159 for ch in value)
    if fmt == "otpauth-totp":
        if any(ch.isspace() for ch in value):
            return False
        parsed = urlparse(value)
        params = parse_qs(parsed.query, keep_blank_values=True)
        secret = params.get("secret", [""])[0]
        issuer = params.get("issuer", [""])[0]
        return (
            parsed.scheme == "otpauth"
            and parsed.netloc == "totp"
            and bool(re.fullmatch(r"/[^/]+", parsed.path))
            and not parsed.fragment
            and len(params) == 5
            and bool(re.fullmatch(r"[A-Z2-7]{32}", secret))
            and bool(re.fullmatch(r"[A-Za-z0-9 ._-]{1,64}", issuer))
            and params.get("algorithm") == ["SHA1"]
            and params.get("digits") == ["6"]
            and params.get("period") == ["30"]
        )
    return False


def check_schema_inclusion(
    producer: dict[str, Any], consumer: dict[str, Any], path: str = "$"
) -> tuple[bool, str | None, Any]:
    """Decide Producer <= Consumer on regular JSON schemas; return (ok, reason, counterexample)."""
    for atom in expand_dnf_atoms(producer):
        ok, reason, witness = _atom_is_subtype(atom, consumer, path)
        if not ok:
            return False, reason, witness
    return True, None, None


def _atom_is_subtype(
    atom: dict[str, Any], consumer: dict[str, Any], path: str
) -> tuple[bool, str | None, Any]:
    for union_key in ("oneOf", "anyOf"):
        if union_key in consumer:
            reasons: list[str] = []
            last_witness = None
            for branch in consumer[union_key]:
                ok, reason, witness = _atom_is_subtype(atom, branch, path)
                if ok:
                    return True, None, None
                if reason:
                    reasons.append(reason)
                last_witness = witness
            return False, f"{path}: no union branch accepts producer ({'; '.join(reasons[:2])})", last_witness

    if "const" in atom:
        val = atom["const"]
        if validate_concrete_value(val, consumer):
            return True, None, None
        return False, f"{path}: constant {val!r} rejected by consumer schema", val

    if "enum" in atom:
        for val in atom["enum"]:
            if not validate_concrete_value(val, consumer):
                return False, f"{path}: enum member {val!r} rejected by consumer schema", val
        return True, None, None

    if "const" in consumer or "enum" in consumer:
        witness = sample_value(atom)
        return False, f"{path}: producer {atom.get('type')} wider than finite consumer set", witness

    p_type = atom.get("type")
    c_type = consumer.get("type")
    if p_type != c_type:
        return False, f"{path}: type mismatch ({p_type!r} vs {c_type!r})", sample_value(atom)

    if p_type in ("null", "boolean"):
        return True, None, None

    if p_type == "integer":
        p_min = atom.get("minimum", -float("inf"))
        p_max = atom.get("maximum", float("inf"))
        c_min = consumer.get("minimum", -float("inf"))
        c_max = consumer.get("maximum", float("inf"))
        if p_min < c_min:
            bad = int(c_min) - 1 if p_min == -float("inf") else int(p_min)
            return False, f"{path}: integer minimum {p_min} < consumer minimum {c_min}", bad
        if p_max > c_max:
            bad = int(c_max) + 1 if p_max == float("inf") else int(p_max)
            return False, f"{path}: integer maximum {p_max} > consumer maximum {c_max}", bad
        return True, None, None

    if p_type == "string":
        return _string_is_subtype(atom, consumer, path)

    if p_type == "array":
        p_min_items = atom.get("minItems", 0)
        c_min_items = consumer.get("minItems", 0)
        if p_min_items < c_min_items:
            return False, f"{path}: minItems {p_min_items} < {c_min_items}", []
        if consumer.get("uniqueItems") and not atom.get("uniqueItems"):
            dup = sample_value(atom.get("items", {"type": "string"}))
            return False, f"{path}: consumer requires uniqueItems", [dup, dup]
        ok, reason, witness = check_schema_inclusion(
            atom.get("items", {}), consumer.get("items", {}), f"{path}[]"
        )
        return (True, None, None) if ok else (False, reason, [witness])

    if p_type == "object":
        return _object_is_subtype(atom, consumer, path)

    return False, f"{path}: unsupported schema node {atom!r}", None


def _string_is_subtype(
    atom: dict[str, Any], consumer: dict[str, Any], path: str
) -> tuple[bool, str | None, Any]:
    p_fmt = atom.get("format")
    c_fmt = consumer.get("format")
    if not _format_is_subtype(p_fmt, c_fmt):
        witness = SAMPLE_BY_FORMAT.get(p_fmt, "unformatted-string") if p_fmt else "not-a-formatted-value"
        return False, f"{path}: string format {p_fmt!r} is not a subtype of {c_fmt!r}", witness
    p_min, p_max, p_bytes = _effective_string_bounds(atom)
    c_min = consumer.get("minLength", 0)
    c_max = consumer.get("maxLength")
    c_bytes = consumer.get("maxUtf8Bytes")
    if p_min < c_min:
        return False, f"{path}: string minLength {p_min} < {c_min}", "a" * p_min
    if c_max is not None and (p_max is None or p_max > c_max):
        bad_len = c_max + 1 if p_max is None else p_max
        return False, f"{path}: string maxLength {p_max} exceeds {c_max}", "a" * bad_len
    if c_bytes is not None and (p_bytes is None or p_bytes > c_bytes):
        bad_bytes = c_bytes + 1 if p_bytes is None else p_bytes
        return False, f"{path}: string maxUtf8Bytes {p_bytes} exceeds {c_bytes}", "é" * bad_bytes
    return True, None, None


def _object_is_subtype(
    atom: dict[str, Any], consumer: dict[str, Any], path: str
) -> tuple[bool, str | None, Any]:
    p_req = set(atom.get("required", ()))
    c_req = set(consumer.get("required", ()))
    missing = sorted(c_req - p_req)
    if missing:
        base = sample_value(atom)
        if isinstance(base, dict):
            base.pop(missing[0], None)
        return False, f"{path}: required consumer field {missing[0]!r} may be omitted by producer", base

    p_props = atom.get("properties", {})
    c_props = consumer.get("properties", {})
    p_add = atom.get("additionalProperties", True)
    c_add = consumer.get("additionalProperties", True)

    if p_add is not False and c_add is False:
        base = sample_value(atom)
        if isinstance(base, dict):
            base["__unexpected_extra_field__"] = "unexpected"
        return False, f"{path}: producer allows additionalProperties while consumer forbids them", base

    for prop_name, p_sub in p_props.items():
        if prop_name in c_props:
            ok, reason, sub_witness = check_schema_inclusion(p_sub, c_props[prop_name], f"{path}.{prop_name}")
            if not ok:
                base = sample_value(atom)
                if isinstance(base, dict):
                    base[prop_name] = sub_witness
                return False, reason, base
        elif c_add is False:
            base = sample_value(atom)
            if isinstance(base, dict) and prop_name not in base:
                base[prop_name] = sample_value(p_sub)
            return False, f"{path}.{prop_name}: extra producer field rejected by deny_unknown_fields", base
        elif isinstance(c_add, dict):
            ok, reason, sub_witness = check_schema_inclusion(p_sub, c_add, f"{path}.{prop_name}")
            if not ok:
                base = sample_value(atom)
                if isinstance(base, dict):
                    base[prop_name] = sub_witness
                return False, reason, base
    return True, None, None


# ---------------------------------------------------------------------------
# Layer 2: Exact QF_BOOL + QF_ENUM + QF_IDL Implication Prover (Bellman-Ford)
# ---------------------------------------------------------------------------


def _desugar(expr: dict[str, Any]) -> dict[str, Any]:
    op = expr["op"]
    if op == "implies":
        return _desugar({"op": "or", "args": [{"op": "not", "arg": expr["lhs"]}, expr["rhs"]]})
    if op == "iff":
        lhs, rhs = expr["lhs"], expr["rhs"]
        return _desugar({
            "op": "or",
            "args": [
                {"op": "and", "args": [lhs, rhs]},
                {"op": "and", "args": [{"op": "not", "arg": lhs}, {"op": "not", "arg": rhs}]},
            ],
        })
    if op == "diff_eq":
        lhs, rhs, offset = expr["lhs"], expr["rhs"], int(expr["offset"])
        return {
            "op": "and",
            "args": [
                {"op": "diff_le", "x": lhs, "y": rhs, "c": offset},
                {"op": "diff_le", "x": rhs, "y": lhs, "c": -offset},
            ],
        }
    if op == "diff_eq_const":
        var, value = expr["var"], int(expr["value"])
        return {
            "op": "and",
            "args": [
                {"op": "le", "lhs": value, "rhs": var},
                {"op": "le", "lhs": var, "rhs": value},
            ],
        }
    if op in ("and", "or"):
        return {"op": op, "args": [_desugar(arg) for arg in expr["args"]]}
    if op == "not":
        return {"op": "not", "arg": _desugar(expr["arg"])}
    return copy.deepcopy(expr)


def _to_nnf(expr: dict[str, Any], negated: bool = False) -> dict[str, Any]:
    op = expr["op"]
    if op == "not":
        return _to_nnf(expr["arg"], not negated)
    if op == "and":
        target = "or" if negated else "and"
        return {"op": target, "args": [_to_nnf(arg, negated) for arg in expr["args"]]}
    if op == "or":
        target = "and" if negated else "or"
        return {"op": target, "args": [_to_nnf(arg, negated) for arg in expr["args"]]}
    if not negated:
        return expr
    if op == "eq":
        return {"op": "neq", "var": expr["var"], "value": expr["value"]}
    if op == "neq":
        return {"op": "eq", "var": expr["var"], "value": expr["value"]}
    if op == "in":
        return {"op": "not_in", "var": expr["var"], "values": list(expr["values"])}
    if op == "not_in":
        return {"op": "in", "var": expr["var"], "values": list(expr["values"])}
    if op == "le":
        # Over integers: !(lhs <= rhs) <==> rhs <= lhs - 1
        lhs, rhs = expr["lhs"], expr["rhs"]
        if isinstance(lhs, int) and isinstance(rhs, int):
            return {"op": "bool_const", "value": not (lhs <= rhs)}
        if isinstance(lhs, str) and isinstance(rhs, int):
            return {"op": "le", "lhs": rhs + 1, "rhs": lhs}
        if isinstance(lhs, int) and isinstance(rhs, str):
            return {"op": "le", "lhs": rhs, "rhs": lhs - 1}
        return {"op": "diff_le", "x": str(rhs), "y": str(lhs), "c": -1}
    if op == "diff_le":
        # Over integers: !(x - y <= c) <==> y - x <= -(c + 1)
        return {"op": "diff_le", "x": expr["y"], "y": expr["x"], "c": -int(expr["c"]) - 1}
    raise ContractProofError(f"Unsupported literal in NNF conversion: {expr!r}")


def _to_dnf(expr: dict[str, Any]) -> list[list[dict[str, Any]]]:
    op = expr["op"]
    if op == "or":
        clauses: list[list[dict[str, Any]]] = []
        for arg in expr["args"]:
            clauses.extend(_to_dnf(arg))
        return clauses
    if op == "and":
        product: list[list[dict[str, Any]]] = [[]]
        for arg in expr["args"]:
            sub = _to_dnf(arg)
            product = [left + right for left in product for right in sub]
        return product
    return [[expr]]


def _solve_clause(
    literals: list[dict[str, Any]], variables: dict[str, dict[str, Any]]
) -> dict[str, Any] | None:
    """Return a concrete satisfying model for one DNF conjunction, or None if UNSAT."""
    domains: dict[str, set[Any]] = {}
    int_nodes: set[str] = {"__zero__"}
    for name, spec in variables.items():
        kind = spec["kind"]
        if kind == "bool":
            domains[name] = {True, False}
        elif kind == "enum":
            domains[name] = set(spec["domain"])
        elif kind == "int":
            int_nodes.add(name)
        else:
            raise ContractProofError(f"Unknown variable kind: {kind!r}")

    edges: list[tuple[str, str, int]] = []
    for lit in literals:
        op = lit["op"]
        if op == "bool_const":
            if not lit["value"]:
                return None
        elif op in ("eq", "neq", "in", "not_in"):
            var = lit["var"]
            allowed = domains[var]
            if op == "eq":
                allowed = {v for v in allowed if type(v) is type(lit["value"]) and v == lit["value"]}
            elif op == "neq":
                allowed = {v for v in allowed if not (type(v) is type(lit["value"]) and v == lit["value"])}
            elif op == "in":
                allowed = {v for v in allowed if v in lit["values"]}
            else:
                allowed = {v for v in allowed if v not in lit["values"]}
            if not allowed:
                return None
            domains[var] = allowed
        elif op == "le":
            lhs, rhs = lit["lhs"], lit["rhs"]
            if isinstance(lhs, int) and isinstance(rhs, int):
                if lhs > rhs:
                    return None
            elif isinstance(lhs, int) and isinstance(rhs, str):
                # lhs <= rhs  <==>  0 - rhs <= -lhs  (edge rhs -> __zero__ weight -lhs)
                int_nodes.add(rhs)
                edges.append((rhs, "__zero__", -lhs))
            elif isinstance(lhs, str) and isinstance(rhs, int):
                # lhs <= rhs  <==>  lhs - 0 <= rhs   (edge __zero__ -> lhs weight rhs)
                int_nodes.add(lhs)
                edges.append(("__zero__", lhs, rhs))
            else:
                # lhs - rhs <= 0  (edge rhs -> lhs weight 0)
                int_nodes.update((str(lhs), str(rhs)))
                edges.append((str(rhs), str(lhs), 0))
        elif op == "diff_le":
            # x - y <= c  (edge y -> x weight c)
            x, y, c = str(lit["x"]), str(lit["y"]), int(lit["c"])
            int_nodes.update((x, y))
            edges.append((y, x, c))
        else:
            raise ContractProofError(f"Unhandled literal in solver: {lit!r}")

    ordered_nodes = sorted(int_nodes)
    dist: dict[str, int] = {node: 0 for node in ordered_nodes}
    for _ in range(len(ordered_nodes) - 1):
        updated = False
        for u, v, weight in edges:
            if dist[u] + weight < dist[v]:
                dist[v] = dist[u] + weight
                updated = True
        if not updated:
            break
    for u, v, weight in edges:
        if dist[u] + weight < dist[v]:
            return None  # Negative cycle ==> UNSAT over Z

    zero_offset = dist["__zero__"]
    model: dict[str, Any] = {}
    for var, allowed in sorted(domains.items()):
        model[var] = sorted(allowed, key=repr)[0]
    for node in ordered_nodes:
        if node != "__zero__":
            model[node] = dist[node] - zero_offset
    return model


def prove_refinement_implication(obligation: dict[str, Any]) -> tuple[bool, dict[str, Any] | None]:
    """Prove backend_premise ==> frontend_conclusion by checking UNSAT(premise & !conclusion)."""
    negated_goal = {
        "op": "and",
        "args": [
            _desugar(obligation["backend_premise"]),
            {"op": "not", "arg": _desugar(obligation["frontend_conclusion"])},
        ],
    }
    nnf = _to_nnf(negated_goal)
    for clause in _to_dnf(nnf):
        witness = _solve_clause(clause, obligation["variables"])
        if witness is not None:
            return False, witness
    return True, None


def verify_contract(contract: dict[str, Any]) -> dict[str, int]:
    """Run all Layer-1 schema inclusions, Layer-2 QF_IDL proofs, and canonical transcript checks."""
    if contract.get("schema_version") != "aiforall.web-backend-contract/v1":
        raise ContractProofError("Unsupported contract schema_version")
    if contract.get("max_safe_js_integer") != MAX_SAFE_JS_INTEGER:
        raise ContractProofError("Contract max_safe_js_integer must equal 2^53 - 1")

    definitions = contract.get("definitions", {})
    operations_by_id: dict[str, dict[str, Any]] = {}
    schema_checks = 0

    for op in contract.get("operations", ()):
        op_id = op["id"]
        operations_by_id[op_id] = op
        if "request" in op:
            fe_req = resolve_schema(op["request"]["frontend_producer_schema"], definitions)
            be_req = resolve_schema(op["request"]["backend_consumer_schema"], definitions)
            ok, reason, witness = check_schema_inclusion(fe_req, be_req, f"{op_id}.request")
            if not ok:
                raise ContractProofError(f"Request subtyping failed for {op_id}: {reason}; witness={witness!r}")
            schema_checks += 1
        if "response" in op:
            be_resp = resolve_schema(op["response"]["backend_producer_schema"], definitions)
            fe_resp = resolve_schema(op["response"]["frontend_consumer_schema"], definitions)
            ok, reason, witness = check_schema_inclusion(be_resp, fe_resp, f"{op_id}.response")
            if not ok:
                raise ContractProofError(f"Response subtyping failed for {op_id}: {reason}; witness={witness!r}")
            schema_checks += 1

    refinement_checks = 0
    for obligation in contract.get("refinement_obligations", ()):
        ok, counterexample = prove_refinement_implication(obligation)
        if not ok:
            raise ContractProofError(
                f"Refinement obligation {obligation['id']} failed; counterexample={counterexample!r}"
            )
        refinement_checks += 1

    transcript_steps = 0
    for transcript in contract.get("canonical_transcripts", ()):
        steps = transcript.get("steps") or [transcript]
        for step in steps:
            op = operations_by_id[step["operation_id"]]
            if "request" in op and "body" in step.get("request", {}):
                req_body = step["request"]["body"]
                fe_req = resolve_schema(op["request"]["frontend_producer_schema"], definitions)
                be_req = resolve_schema(op["request"]["backend_consumer_schema"], definitions)
                if not (validate_concrete_value(req_body, fe_req) and validate_concrete_value(req_body, be_req)):
                    raise ContractProofError(f"Transcript {transcript['id']} request violates {op['id']}")
            resp = step["response"]
            if resp["status"] != op["response"]["status"]:
                raise ContractProofError(f"Transcript {transcript['id']} status mismatch for {op['id']}")
            be_resp = resolve_schema(op["response"]["backend_producer_schema"], definitions)
            fe_resp = resolve_schema(op["response"]["frontend_consumer_schema"], definitions)
            if not (validate_concrete_value(resp["body"], be_resp) and validate_concrete_value(resp["body"], fe_resp)):
                raise ContractProofError(f"Transcript {transcript['id']} response violates {op['id']}")
            required_headers = op["response"].get("required_headers", {})
            headers = {k.lower(): v for k, v in resp.get("headers", {}).items()}
            for h_name, rule in required_headers.items():
                actual = headers.get(h_name.lower())
                if rule == "quoted-version":
                    expected_etag = f"\"{resp['body'].get('version')}\""
                    if "version" in resp["body"] and actual != expected_etag:
                        raise ContractProofError(f"Transcript {transcript['id']} ETag {actual!r} != {expected_etag!r}")
                elif actual != rule:
                    raise ContractProofError(f"Transcript {transcript['id']} missing header {h_name}={rule!r}")
            transcript_steps += 1

    return {
        "schema_inclusions_proven": schema_checks,
        "refinements_proven": refinement_checks,
        "transcript_steps_verified": transcript_steps,
    }


def verify_mutations(contract: dict[str, Any]) -> int:
    """Apply deliberate breaking mutations and prove 100% mutant kill rate."""
    mutants: list[tuple[str, Any]] = []

    def add_mutant(name: str, mutator: Any) -> None:
        clone = copy.deepcopy(contract)
        mutator(clone)
        mutants.append((name, clone))

    # M1: Widen Rust u64 positive integer beyond IEEE-754 MAX_SAFE_INTEGER (2^53 - 1 -> 2^63 - 1)
    def _m1(c: dict[str, Any]) -> None:
        for op in c["operations"]:
            if op["id"] == "hive.work_connections.detail":
                op["response"]["backend_producer_schema"]["oneOf"][0]["properties"]["version"] = {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": (1 << 63) - 1,
                }

    add_mutant("u64_exceeds_js_max_safe_integer", _m1)

    # M2: Allow CAS expected_version == 2^53 - 1 so committed_version = 2^53 overflows safe integer
    def _m2(c: dict[str, Any]) -> None:
        for ob in c["refinement_obligations"]:
            if ob["id"] == "hive.cas_mutation.version_increment_and_etag":
                ob["backend_premise"]["args"][1]["rhs"] = MAX_SAFE_JS_INTEGER

    add_mutant("cas_expected_version_off_by_one_overflow", _m2)

    # M3: Drop active_revision <= revision constraint on enabled connection
    def _m3(c: dict[str, Any]) -> None:
        for ob in c["refinement_obligations"]:
            if ob["id"] == "hive.policy.state_and_active_revision_invariants":
                enabled_branch = ob["backend_premise"]["args"][8]["args"][0]["args"]
                ob["backend_premise"]["args"][8]["args"][0]["args"] = [
                    lit for lit in enabled_branch if lit.get("rhs") != "revision"
                ]

    add_mutant("enabled_active_revision_exceeds_revision", _m3)

    # M4: Allow state == "enabled" with null active_revision in backend producer schema
    def _m4(c: dict[str, Any]) -> None:
        c["definitions"]["HiveConnectionSummaryBackend"]["oneOf"][0]["properties"]["active_revision"] = {
            "type": "null"
        }

    add_mutant("enabled_connection_with_null_active_revision", _m4)

    # M5: Allow nil UUID on Hive connection_id while frontend rejects nil UUID
    def _m5(c: dict[str, Any]) -> None:
        c["definitions"]["HiveConnectionSummaryBackend"]["oneOf"][0]["properties"]["connection_id"] = {
            "$ref": "#/definitions/Uuid"
        }

    add_mutant("nil_uuid_on_hive_connection_id", _m5)

    # M6: Frontend sends undocumented field to #[serde(deny_unknown_fields)] RustChallengeBody
    def _m6(c: dict[str, Any]) -> None:
        for op in c["operations"]:
            if op["id"] == "iam.browser.challenge":
                op["request"]["frontend_producer_schema"]["oneOf"][0]["properties"]["unexpected_flag"] = {
                    "type": "boolean"
                }

    add_mutant("frontend_unknown_field_against_deny_unknown_fields", _m6)

    # M7: Allow enabled && enrollment_available simultaneously on TOTP status
    def _m7(c: dict[str, Any]) -> None:
        for ob in c["refinement_obligations"]:
            if ob["id"] == "iam.totp.enabled_excludes_enrollment_available":
                ob["backend_premise"] = {"op": "eq", "var": "enabled", "value": True}

    add_mutant("totp_enabled_and_enrollment_available_both_true", _m7)

    # M8: Mismatch ETag header on Hive transcript response
    def _m8(c: dict[str, Any]) -> None:
        for tr in c["canonical_transcripts"]:
            if tr["id"] == "hive.work_connections.create_draft_test_enable_lifecycle":
                tr["steps"][0]["response"]["headers"]["etag"] = "\"999\""

    add_mutant("hive_transcript_etag_mismatch", _m8)

    killed = 0
    for name, mutated in mutants:
        try:
            verify_contract(mutated)
        except ContractProofError:
            killed += 1
            continue
        raise ContractProofError(f"Surviving contract mutant: {name}")
    return killed


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    verify_cmd = sub.add_parser("verify")
    verify_cmd.add_argument("--contract", type=Path, required=True)
    verify_cmd.add_argument("--verify-mutations", action="store_true")
    args = parser.parse_args(argv)

    contract = json.loads(args.contract.read_text(encoding="utf-8"))
    summary = verify_contract(contract)
    if args.verify_mutations:
        summary["mutants_killed"] = verify_mutations(contract)
    print(json.dumps(summary, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
