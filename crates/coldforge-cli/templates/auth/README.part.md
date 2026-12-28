
## Accounts

- `src/accounts.rs` has everything behind the pages: the `User` that pages, actions and guards
  take as an argument, signing in, and the emailed links. It is your code: change it freely.
- People sign up with their address only, and choose a password with the link they are sent. So an
  address is confirmed before the first sign-in, and nobody can take one that is not theirs.
- `app/account/guard.rs` keeps the folder for people who are signed in, actions included. Copy it
  into any other folder.
- No form says whether an address has an account. Keep it so when you change the texts.
- `migrations/0002_create_accounts.sql` adds the two tables.

Emails wait in the database as jobs, so none is lost when the mail server is down or the app
restarts. Under `coldforge dev` nothing is sent: read them at <http://127.0.0.1:3000/_cf/mail>.
Production needs these, and does not start without them:

| Setting | For example |
| --- | --- |
| `COLDFORGE_SMTP_URL` | `smtps://user:password@smtp.example.com` |
| `COLDFORGE_MAIL_FROM` | `__NAME__ <hello@example.com>` |
| `COLDFORGE_URL` | `https://example.com`, which links in emails start with |

**Behind a proxy, also set `COLDFORGE_TRUSTED_PROXIES`** to its address, such as `127.0.0.1` or
`172.16.0.0/12`. Without it every visitor seems to be the proxy: they share one limit on attempts,
and a stranger can use up someone else's.

Sessions live in an encrypted cookie for 14 days after they were last used. Signing out removes
it from this browser; "Sign out everywhere", like a new password, ends every session of the account,
copied ones too. The limits on attempts (`Limits` in `src/accounts.rs`) count in each
instance of the app on its own. An address has a limit of its own for tries from everywhere, so
someone with many computers can keep its owner from signing in for a while, though not get in.
