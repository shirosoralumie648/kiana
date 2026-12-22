# Administrator console

The console is disabled unless the deployment owner sets `ADMIN_GITHUB_IDS` to a comma-separated list of immutable numeric GitHub account IDs. Usernames, local flags and browser content cannot confer the role. Ordinary browsers, device tokens and disabled setups receive 404 from administrator APIs. A browser session less than ten minutes old is required to change settings.

The admin page controls account registration mode, allowlisted IDs, default and per-account daily request limits, and order or activation of models already registered in the trusted deployment catalog. An account switch does not affect existing account access. Model options display the presence of their Worker Secret, and admin responses do not expose the secret value or upstream URL. The environment remains the authority for upstream destinations and provider metadata. Model endpoint creation/editing and upstream probes are pending. Quota-window policy still uses the existing deployment bindings.

Configuration writes compare the operator's revision before committing. Rollback creates a new revision from its predecessor. Account changes are appended to a separate audit log. The same D1 insert applies the account state and removes current browser sessions and device authorization when disabling an account. Relay closure is attempted after the authorization change. Neither audit nor account usage views read conversations, tickets or backups. Recent request data comes from the same metadata-only gateway records used by the user console.

## Local acceptance

After rebuilding the Worker, run `node --test --test-concurrency=1 test/admin_console.test.mjs` inside `cloud`. Tests use a synthetic local GitHub identity fixture and temporary account records. The SQLite transition was checked independently. No deployment is performed by the tests.
