# Audit of 73fde4c • 15 December 2026

| Priority | Finding | Remediation |
|---|---|---|
| P0 | Seven pages share one numeric selection and stale fields. Busy callbacks can leave a rejected target selected. | Four workspaces, ID-based changes and controller guards. |
| P0 | Stop overwrites a previous recording. Copy replaces the custom list and clones nested IDs. | Stage new takes and require an explicit destination. |
| P0 | Pause holds the state lock during cleanup. A countdown can lose pause. Failed releases discard mouse ownership. Rounded points can escape client bounds. | Check transitions, ownership and bounds. Preserve the existing single-cycle test override. |
| P1 | Nested edits require JSON. The generic form parses irrelevant fields. Registered shortcuts and capture can both fire. | Visual timeline, typed inspector and individual shortcut capture. |
| P1 | 100 ms idle poll, repeated serialization of unchanged profiles, synchronous enumeration and eager row formatting. | Debounce changes, move IO and enumeration to workers, virtualize rows. |
| P1 | Writer can exceed reader’s size limit. Duplicate IDs accepted. | Symmetric limits and ID repair. |
| P2 | Stale shortcut labels, tray without context, no placement restore or favorites. | Bind current state and verify scaled layouts. |

Original release hash matched the validation record. An isolated 15.0035 s sample on 12 processors measured 0.65945% CPU, 26.098 MiB working set, 7.590 MiB private memory and 12,288,512 bytes on disk.
