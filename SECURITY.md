<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# Security policy

## Reporting a vulnerability

Please report security problems privately through GitHub's
[private vulnerability reporting](https://github.com/holzcloud/holzWave/security/advisories/new), not in a public
issue or discussion. Include the version, the platform, what you did and what happened, and if you can, the smallest
steps that show it.

You get an answer within seven days. A confirmed problem is fixed in the next release and named in its release notes,
with credit if you want it.

## Supported versions

Every `0.0.x` release of holzWave, `0.0.1` included, is a pre-release. Only the latest release gets security fixes; older prereleases do not.

## Scope

In scope: the app on every platform, `wsh`, the browser build and its server, the sync and the SSH connections, the
build and release scripts of this repository. Out of scope: problems in the operating system, the WebView or a
third-party service holzWave talks to (report those to their makers), and attacks that need an already compromised
account on the machine.
