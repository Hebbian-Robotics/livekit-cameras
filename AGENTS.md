# Agent guide

Read [CONTRIBUTING.md](CONTRIBUTING.md). Keep this repository generic and independent
of its consumers. Never commit room tokens, API keys, private invites or recordings.
Use descriptive names and test observable outcomes rather than library internals.
Exercise room setup and device selection through the same entry points the app
uses. Check decoded pixels and recorder events against independent expectations.
When testing a rejected or late event, show that the valid path still succeeds.
Test produced artifacts and formats through the same construction production
uses: decode QR output and compose metric labels with the production helpers
rather than duplicating format strings or payloads in the test.
