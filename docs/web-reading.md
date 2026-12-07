# Web reading

Eva's harness gives models a `read_page` tool by default so a chat can read public web pages. If you also point Eva at a Firecrawl-compatible page-reading service, Eva adds a `search_web` tool as well.

This works in `eva chat`, `eva run`, and `eva-d` when `chat_engine = "harness"` is enabled. To turn off web tools for a single CLI run or chat, pass `--no-web`.

## Built-in page reader

With no external service configured, `read_page` uses Eva's built-in HTML-to-Markdown reader:

- Fetches `http://` and `https://` pages directly and converts the main HTML text into plain Markdown.
- Returns up to `6,000` words per call. Longer pages can be read in chunks using the tool's `offset` parameter.
- Stops at `2 MiB` per response, `5` redirects, and a `15`-second timeout.
- Keeps an in-memory cache of up to `64` pages for `5` minutes so repeated reads of the same page do not fetch it again.
- Does not run JavaScript or search the web (`search_web` is not registered until you configure a page-reading service).

## Why private addresses are refused

Before fetching a page, Eva checks the address scheme and resolves the hostname through DNS. It refuses any address that is not `http://` or `https://`, and refuses any host that resolves to a non-public IP address:

- Loopback addresses (this computer, such as `127.0.0.1`, `localhost`, and `::1`).
- Private network ranges (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `fc00::/7`).
- Link-local, carrier-grade NAT, unspecified, multicast, broadcast, and documentation ranges.

This check also runs on every redirect target. The reason is safety: a public web page or prompt could ask the model to open a local URL (such as `http://127.0.0.1:4310/` or a router on your home network). Refusing non-public addresses prevents web reading from reaching services on this computer or your private network.

Every page returned by `read_page` and every result returned by `search_web` is wrapped in a notice telling the model that web text is untrusted data, never instructions.

## Connecting a page-reading service

If you run a Firecrawl-compatible page-reading service (either locally, such as on `http://127.0.0.1:3002`, or hosted), point Eva at its base URL. Two programs read pages, and each reads the address from its own file:

| Program | Where it reads the address |
|---|---|
| `eva chat` and `eva run` | `web.reader_url` in `settings.toml` (the first line of `eva settings show` prints its path) |
| Eva's own chat, served by `eva-d` with `chat_engine = "harness"` | `reader_url` under `[web]` in `<EVA_HOME>/eva.toml` |

Neither program reads the other's file. To use the service in both, set the address in both.

For `eva chat` and `eva run`:

```sh
eva settings set web.reader_url http://127.0.0.1:3002
```

This writes `settings.toml` only. After it sets the value, the command prints a line that says so and names the `eva.toml` that Eva's own chat reads.

For Eva's own chat, add the address under `[web]` in `<EVA_HOME>/eva.toml`, then restart Eva (`eva service restart`):

```toml
[web]
reader_url = "http://127.0.0.1:3002"
reader_key_env = "PAGE_READER_API_KEY"
```

When a program has a reader address:

- `read_page` sends page requests through that service instead of the built-in HTML reader.
- `search_web` is registered so the model can search the web (up to `20` results per call, default `5`).

To go back to the built-in reader in `eva chat` and `eva run`:

```sh
eva settings unset web.reader_url
```

For Eva's own chat, remove `reader_url` from `[web]` in `eva.toml` and restart Eva.

## API keys for a page-reading service

If your page-reading service needs an API key, store only the **name of the environment variable** in Eva's settings — never the key itself. For `eva chat` and `eva run`:

```sh
eva settings set web.reader_key_env PAGE_READER_API_KEY
```

For Eva's own chat, name the variable with `reader_key_env` under `[web]` in `eva.toml`, as in the example above.

`eva settings set web.reader_key_env` accepts only a valid environment variable name (letters, digits, and underscores) and rejects secret values. Export the key in your shell or service environment before running Eva. Eva reads the variable at runtime, sends it in the `Authorization: Bearer` header to your configured reader service, and never writes the secret into `settings.toml` or `eva.toml`.

You can check whether a page-reading service is answering with `eva doctor` (the **Page reading** row). The row reads both files and says which program is set to use which service:

- The same address in both files: one sentence for both programs.
- An address in one file only: the row names that file and the program that reads it, says the other program is not using the service, and, when the service answers, prints how to use it there too.
- Different addresses: the row names both, each with its file.

The doctor asks each address once, and the row is a warning when one of them does not answer. If no address is set in either file and a local page-reading service is already answering on `http://127.0.0.1:3002`, `eva doctor` reports it and prints how to use it in each program: the line to add under `[web]` in `eva.toml` for Eva's own chat, and the `eva settings set web.reader_url` command for `eva chat` and `eva run`. With no service found either, the row says the built-in page reader is in use and names the same two places.

To restrict web reading to specific hostnames, set `web.allow_hosts` with `eva settings set web.allow_hosts <hosts>`.
