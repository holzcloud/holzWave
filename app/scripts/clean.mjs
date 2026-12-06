// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Empty dist before every build, so a file removed from src/ also disappears from the bundle.
import { rmSync } from "node:fs";
rmSync("dist", { recursive: true, force: true });
