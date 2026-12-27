# Golden settings files

`settings/`: the exact `settings.json` after `handtrue enable`, for files with
comments, trailing commas, tabs and existing hooks. A mismatch writes a
`*.snap.new`; review the difference (`cargo insta review`) before accepting it.
