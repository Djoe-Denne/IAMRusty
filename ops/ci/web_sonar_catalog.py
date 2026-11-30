"""Export an exact TypeScript rule inventory for manual Web profile qualification."""

import argparse
import csv
import json
import sys
from urllib.parse import urlencode
from urllib.request import urlopen


PAGE_SIZE = 200
API = "https://sonarcloud.io/api/rules/search"


def catalog(organization, profile, **filters):
    rules, actives = {}, {}
    total, page = None, 1
    while True:
        query = urlencode({
            "organization": organization, "qprofile": profile, "languages": "ts",
            "ps": PAGE_SIZE, "p": page, **filters,
        })
        with urlopen(f"{API}?{query}", timeout=15) as response:
            data = json.load(response)
        if total is not None and total != data["total"]:
            raise ValueError("Sonar rule count changed during pagination")
        total = data["total"]
        for rule in data["rules"]:
            key = rule["key"]
            if key in rules:
                raise ValueError(f"Duplicate rule during pagination: {key}")
            rules[key] = rule
        actives.update(data.get("actives", {}))
        if len(rules) == total:
            return rules, actives
        if not data["rules"] or len(rules) > total:
            raise ValueError("Incomplete Sonar rule catalog")
        page += 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--organization", required=True)
    parser.add_argument("--profile", required=True)
    args = parser.parse_args()
    rules, _ = catalog(args.organization, args.profile)
    active, settings = catalog(args.organization, args.profile, activation="true", f="actives")
    inactive, _ = catalog(args.organization, args.profile, activation="false")
    if active.keys() & inactive.keys() or active.keys() | inactive.keys() != rules.keys():
        raise ValueError("Profile activation does not partition the catalog")

    writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    writer.writerow(("rule", "title", "state", "type", "scope", "tags",
                     "activated", "default_parameters", "profile_parameters"))
    for key, rule in sorted(rules.items()):
        overrides = [entry for entry in settings.get(key, []) if entry["qProfile"] == args.profile]
        if len(overrides) != int(key in active):
            raise ValueError(f"Ambiguous profile activation: {key}")
        defaults = {param["key"]: param.get("defaultValue") for param in rule.get("params", [])}
        effective = {param["key"]: param["value"] for entry in overrides for param in entry["params"]}
        writer.writerow((key, rule["name"], rule["status"], rule["type"], rule["scope"],
                         ",".join(sorted(rule.get("sysTags", []))), key in active,
                         json.dumps(defaults, sort_keys=True), json.dumps(effective, sort_keys=True)))


if __name__ == "__main__":
    main()
