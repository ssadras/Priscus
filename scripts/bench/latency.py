#!/usr/bin/env python3
"""Time every dashboard GET endpoint over one logged-in connection; exit 1 if any p95 is over budget."""

import argparse
import http.client
import json
import statistics
import sys
import time
from urllib.parse import urlsplit

from seed import EMAIL, PASSWORD

P95_BUDGET_MS = 100


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--url", required=True)
    parser.add_argument("--requests", type=int, default=200)
    args = parser.parse_args()

    origin = urlsplit(args.url)
    connection = http.client.HTTPConnection(origin.hostname, origin.port)

    def request(method, path, body=None):
        headers = {"Content-Type": "application/json", "Origin": args.url, "Cookie": cookie}
        connection.request(method, path, body and json.dumps(body), headers)
        response = connection.getresponse()
        data = response.read()
        if response.status != 200:
            sys.exit(f"{method} {path}: {response.status} {data[:200]!r}")
        return response, json.loads(data)

    cookie = ""
    response, _ = request("POST", "/api/v1/auth/login", {"email": EMAIL, "password": PASSWORD})
    cookie = response.getheader("Set-Cookie").split(";")[0]

    host_id = request("GET", "/api/v1/hosts")[1][0]["id"]
    package = request("GET", "/api/v1/packages?ecosystem=pypi&limit=1")[1]["packages"][0]
    endpoints = [
        "/api/v1/overview",
        "/api/v1/hosts",
        f"/api/v1/hosts/{host_id}/packages",
        "/api/v1/packages?q=lib",
        f"/api/v1/packages/{package['ecosystem']}/{package['name']}",
        "/api/v1/status",
    ]

    over_budget = False
    print(f"{'endpoint':<48} {'p50 ms':>8} {'p95 ms':>8}")
    for path in endpoints:
        times_ms = []
        for _ in range(args.requests):
            started = time.perf_counter()
            request("GET", path)
            times_ms.append((time.perf_counter() - started) * 1000)
        p50 = statistics.median(times_ms)
        p95 = statistics.quantiles(times_ms, n=20)[-1]
        over_budget |= p95 > P95_BUDGET_MS
        print(f"{path:<48} {p50:>8.1f} {p95:>8.1f}{'  OVER BUDGET' if p95 > P95_BUDGET_MS else ''}")
    sys.exit(1 if over_budget else 0)


if __name__ == "__main__":
    main()
