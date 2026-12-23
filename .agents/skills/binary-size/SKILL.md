---
name: binary-size
description: Measures the size of ccusage native packages and checks release-profile changes.
paths:
  - 'blood/**'
  - 'package.nix'
  - 'nix/platforms.nix'
---

# Native binary size

Compare the staged `bin/ccusage` or `bin/ccusage.exe` of each target against the
same target at the baseline revision. Keep the architecture, stripping and
telemetry setting identical. Include the baseline and candidate byte counts
and the difference. State any missing target instead of substituting a
different architecture.

Use `binary-size.yaml` for release-profile or packaging changes when running
CI comparisons. Attach the run and size table to the PR. Investigate code,
linked libraries and bundled data separately before dropping functionality
or changing target requirements. Leave binary packers and dynamic linking
experiments opt-in.
