---
name: file_management
description: Find, classify, organize and deduplicate files within the requested scope.
---
For discovery and bulk operations read inventory. Prefer a registered workspace index over a wide filesystem walk. Respect the user's latest scope and verify current files on their source device.

Start with the named folder, workspace and known indexes. Use file.find for paths and file.grep for text. Expand to a wider search only within the requested scope and when needed. Avoid following symlink cycles. Track unreadable locations and distinguish partial counts from complete results.

For duplicates, group by size then compare content digests and confirm matching bytes before any destructive change. Distinguish hard links, related versions and same-name files with different content. Keep a clear rule for which copy to retain.

For bulk moves or renames, check destination conflicts, case folding and available space. Preserve metadata and keep a reversible mapping. Deletion or overwrite requires authorization for the affected files. Reconcile source and destination counts and verify transferred content before removing originals.
