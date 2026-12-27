# Web reading

**Already have a public URL?** Eva Native can read ordinary HTML pages with `read_page`. No browser, key or Firecrawl installation is required. Ask Eva to read the URL and summarize what it found.

**Want to use Firecrawl on the Eva host?** On macOS or Linux, install [Firecrawl Local](plugins.md#firecrawl-local) in Plugins and share its page reader with the agent you choose. This plugin reads one public URL at a time. It does not configure a Firecrawl server.

**Looking for a page?** Every agent that runs on Eva Native can search with `search_web`. It needs no key, no account and no setup. See [Web search](#web-search).

These built-in tools work in `eva chat`, `eva run` and Eva Native (`chat_engine = "harness"`). Pass `--no-web` for one CLI run or chat. To turn off the daemon’s built-in web tools, set `enabled = false` under `[web]` in `eva.toml` and restart Eva. Plugin permissions for OMP, Pi and other agents stay separate.

The workspace MCP server (`eva mcp serve`) calls the tools `eva_web_read` and `eva_web_search`. Both appear in the tool list, including in read-only mode, and work without a reader service.

## Web search

`search_web` tries one source at a time for up to 25 seconds. **Automatic** uses this order.

1. [SearXNG](https://docs.searxng.org/) if you saved its address, then any [Firecrawl service](#connecting-a-page-reading-service) you configured.
2. DuckDuckGo, Parallel, Keenable and Exa. These public sources need no API key.

A source that is slow, finds nothing, has reached its free limit or checks for robots is skipped, and Eva asks the next one. It then rests for a while (10 minutes at a limit or a check, 2 minutes after an error, 1 minute after an empty answer), so the next search does not wait for it again. The result starts with the source that answered and names the ones that did not. Eva says that it is Eva when it asks, and never works around a block.

For news, the model asks for recent results. A source that can narrow a search to recent pages does so, and dates are shown when the source gives them.

Each source Eva asks sees your search terms and the network address of the computer making the request. Even when SearXNG runs on your computer, it sends your terms to its search engines.

Open **Settings → Web search** to see the order and choose which services Eva may ask.

- **Automatic** uses the order above.
- Choosing a source **first** moves it to the front and keeps the remaining sources as fallbacks.
- **Only my own search service** limits Eva to the services you configured. Without a working service, search stops there.
- **Off** disables search. Agents can still read pages by address if web tools are enabled.
  Switching search back on in Tools restores the previous source choice. If there is no saved
  choice, Tools directs you to Settings to pick one.

Saving a setting sends no test query. **Try a search** sends “weather forecast” using the saved order and shows which source answered. The choice applies from the next message in Chat, routines, Work with Eva Native, `eva chat`, `eva run` and `eva mcp serve`.

### Set up SearXNG and Firecrawl Local

We recommend SearXNG for free search on the computer running Eva. If you already have a server, enable `json` under `search.formats` in its `settings.yml` and save its address in **Settings → Web search**. Saving an address keeps your chosen mode. To remove an address while **SearXNG first** is selected, choose another mode first.

For a new setup, run `eva setup --batteries balanced` on the computer running Eva. To install just the search and page-reading tools, run `eva batteries install searxng firecrawl` there.

- The SearXNG installer uses Docker 28 or later. `eva batteries try searxng` checks JSON support without sending search terms.
- [Firecrawl Local](plugins.md#firecrawl-local) is a Rust tool for reading public pages on macOS and Linux. It is separate from the Firecrawl search service.

The same search settings are available from the terminal.

```sh
eva settings set web.search duckduckgo
eva settings set web.searxng_url http://127.0.0.1:8888
eva settings set web.search off
```

`web.search` takes `auto`, `own`, `off`, `searxng`, `firecrawl`, `duckduckgo`, `parallel`, `keenable` or `exa`.

A routine that uses a browser with your sign-ins gets no web search, see [Safety](safety.md#unattended-runs-routines).

## Sources of an answer

Eva Native tells the model to open the pages it relies on, to put the link beside each claim, also in files, and to say what it could not confirm.

In Work, a line under the answer lists the pages of that turn, for example **Sources: 6 pages, 2 opened**. Open it for the links. Eva makes this list from what its tools found and opened, not from the words of the model. A link in the answer or in a text file of that turn that no tool showed in this session is marked **not opened by Eva**. Check such a link yourself. In Chat, the steps under the answer show the searches and pages.

When you ask for research, a fact check or sources, and the answer or the files name no page although the web was used, Eva asks the model once to add the links. The step is called **Adding the sources**. It never happens twice for one message, and never for other work.

## Built-in page reader

With no external service configured, `read_page` uses Eva’s built-in HTML-to-Markdown reader with these defaults.

- Fetches `http://` and `https://` pages directly and converts the main HTML text into plain Markdown.
- Returns `6,000` words by default. Longer pages can be read in chunks using the tool's `offset` parameter.
- Stops at `2 MiB` per response, `5` redirects, and a `15`-second timeout.
- Keeps up to `64` pages in memory for `5` minutes while the same reader is running.
- Does not run JavaScript.

Some sites block automated requests, require sign-in or show their content only after JavaScript runs. If a site returns HTTP 403, check whether it provides a public documentation page or another permitted way to read the content.

## Why private addresses are refused

Before fetching a page, Eva checks the address scheme and resolves the hostname through DNS. It refuses any address that is not `http://` or `https://`, and refuses any host that resolves to a non-public IP address:

- Loopback addresses (this computer, such as `127.0.0.1`, `localhost`, and `::1`).
- Private network ranges (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `fc00::/7`).
- Link-local, carrier-grade NAT, unspecified, multicast, broadcast, and documentation ranges.

The built-in reader also checks every redirect target. With an external reader, Eva checks the requested page URL before forwarding it. The service is responsible for redirects and outbound network access from its own host.

Leave `web.allow_hosts` empty unless you deliberately want to permit a particular private host. Each entry makes an exception to the private-address check. Public sites remain available. No exception is needed to configure a local Firecrawl service.

Every page returned by `read_page` and every result returned by `search_web` is wrapped in a notice telling the model that web text is untrusted data, never instructions.

## Connecting a page-reading service

If you already run a trusted Firecrawl v2 service, use its **API base URL** as seen by Eva. For a service on the same host this is often `http://127.0.0.1:3002`. Inside a container, use the address reachable from the container. Eva sends your page URLs and search terms to this service. A self-hosted service may still forward queries to an [external search provider](https://github.com/firecrawl/firecrawl/blob/v2.11.162/apps/api/src/search/v2/index.ts). Use HTTPS for a remote service.

Eva calls [`/v2/scrape`](https://docs.firecrawl.dev/api-reference/endpoint/scrape) and [`/v2/search`](https://docs.firecrawl.dev/api-reference/endpoint/search) directly. Leave these paths off the base URL. No separate MCP adapter, Node package or change to a working Compose installation is needed. The hosted Firecrawl plugins in the catalogue use a different service. For a new installation, review [Firecrawl’s self-hosting guide](https://docs.firecrawl.dev/contributing/self-host) and keep an unauthenticated service private.

| Program | Where it reads the address |
|---|---|
| `eva chat --local`, `eva run` and `eva mcp serve` | `web.reader_url` in `settings.toml` (the first line of `eva settings show` prints its path) |
| Eva Native (also from `eva chat`) and the daemon’s HTTP MCP server | `reader_url` under `[web]` in `<EVA_HOME>/eva.toml` |

To use the same service in the CLI and the daemon, set the address in both files.

For the CLI, set the address and restart any running `eva mcp serve` process.

```sh
eva settings set web.reader_url http://127.0.0.1:3002
```

This writes `settings.toml` only. The command also shows where to find the daemon’s `eva.toml`.

For Eva Native, add the address under `[web]` in `<EVA_HOME>/eva.toml`, then restart Eva (`eva service restart`).

```toml
[web]
reader_url = "http://127.0.0.1:3002"
```

Once configured, check each capability separately.

- Ask Eva to read a specific public documentation page. `read_page` sends its URL to the service.
- Ask Eva to search for a public topic. `search_web` returns up to `20` results per call, with `5` by default.

The service may finish a scrape even when the site refuses the request. Eva checks the page status when the service supplies it. A page error such as HTTP 403, missing Markdown or a missing search response is reported as an error.

To go back to the built-in reader in the CLI, remove the address and restart any running `eva mcp serve` process.

```sh
eva settings unset web.reader_url
```

For Eva Native, remove `reader_url` from `[web]` in `eva.toml` and restart Eva.

## API keys for a page-reading service

If your service needs an API key, store only the **name of the environment variable** in Eva's settings. Run this command for the CLI.

```sh
eva settings set web.reader_key_env PAGE_READER_API_KEY
```

For Eva Native, add `reader_key_env = "PAGE_READER_API_KEY"` under `[web]` in `eva.toml`. When changing services, remove any old key setting before connecting to the new address. In the CLI, run `eva settings unset web.reader_key_env`.

`eva settings set web.reader_key_env` accepts only a valid environment variable name (letters, digits, and underscores) and rejects secret values. Export the key in your shell or service environment before running Eva. Eva reads the variable at runtime, sends it in the `Authorization: Bearer` header to your configured reader service, and never writes the secret into `settings.toml` or `eva.toml`.

## Check the connection

The **Page reading** row in `eva doctor` reads both files and tells you which service each program uses.

- The same address in both files: one sentence for both programs.
- An address in one file only: the row names that file and the program that reads it, says the other program is not using the service, and, when the service answers, prints how to use it there too.
- Different addresses: the row names both, each with its file.

The doctor asks each address once, and the row is a warning when one of them does not answer. If no address is set in either file and a local page-reading service is already answering on `http://127.0.0.1:3002`, `eva doctor` reports it and prints how to use it in each program: the line to add under `[web]` in `eva.toml` for Eva's own chat, and the `eva settings set web.reader_url` command for `eva chat` and `eva run`. With no service found either, the row says the built-in page reader is in use and names the same two places.

The doctor check tells you whether a service answered. Try a public page and a separate search to verify the two operations.
