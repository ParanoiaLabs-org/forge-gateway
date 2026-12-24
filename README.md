# forge-gateway

Agent access to a private Forgejo, without handing any agent a Forgejo token.

One small Rust service sits next to Forgejo. Agents reach it with plain `git`,
with `fj`, with `curl`, with git bundles, or through MCP tools. It holds one
Forgejo bot token per agent and never gives it out. What agents get instead
are **links**: short-lived, scoped, revocable URLs.

Nothing here is specific to one AI vendor. It is HTTP, git and MCP.

## What an agent can do

| Way in | How |
|---|---|
| `git` | `git clone https://GATEWAY/c/TOKEN/OWNER/REPO.git`, then fetch and push as usual |
| `fj` | `fj -H https://link:TOKEN@GATEWAY repo view OWNER/REPO`, no key stored |
| REST | `curl https://GATEWAY/c/TOKEN/api/v1/repos/OWNER/REPO/pulls` |
| Bundles over HTTP | `POST` or `GET https://GATEWAY/c/TOKEN/-/bundle/OWNER/REPO` |
| MCP | tools at `https://GATEWAY/mcp`, including bundles in chunks for agents with no network |
| Pull requests | `git push origin HEAD:refs/for/main/my-topic -o title="..."` (Forgejo's AGit flow), or `pull_request` on a bundle push |

A link comes in two forms that carry the same token:

- **Path form** `https://GATEWAY/c/TOKEN/...` for git, curl and bundles.
- **Credential form** `https://link:TOKEN@GATEWAY` for `fj` and git. `fj`
  drops any path prefix from its host (checked in its source, forgejo-api
  0.12), so it needs this form. The token must sit in the password slot:
  `fj` blanks the user name for repository commands.

An agent gets a link by calling the `mint_link` MCP tool, or
`POST /agent/v1/links`, with its agent secret. The secret lives in the
agent's connector settings or environment, never in a chat.

## What a link cannot do

- Reach a repository outside the agent's `repos` list, even one the bot
  account can see on Forgejo.
- Push outside `refs/heads/agents/<agent>/*` (configurable). The gateway
  reads the ref commands at the start of every push and refuses the whole
  push if one ref is outside, with a per-ref message git prints. Nothing
  reaches Forgejo in that case.
- Change files, branches, tags or releases through the API. Those calls are
  absent from the allowlist, so refs only move through git, where they are
  checked. The API is open for reads of in-scope repositories, and for
  writing issues, comments and pull requests.
- Merge, unless the agent is granted `merge`.
- Outlive its expiry, or a revocation by the agent or the admin.

Permissions are `read`, `push`, `pulls`, `issues` and `merge`. An agent gets
the first four unless you say otherwise. A link can ask for less than its
agent has, never more; a later config change narrows links already minted.

Keep `main` protected in Forgejo as well. The gateway's rule and Forgejo's
branch protection are two separate locks.

## Deploy on NixOS

Add the flake and the module:

```nix
{
  inputs.forge-gateway.url = "git+https://YOUR-FORGE/you/forge-gateway";

  # in your host's modules:
  imports = [ inputs.forge-gateway.nixosModules.default ];

  services.forge-gateway = {
    enable = true;
    publicUrl = "https://git-gw.example.org";
    provisionBots.enable = true;          # creates agent-<name> accounts and tokens
    agents.claude = {
      secretHash = "…";                   # from `forge-gateway gen-secret`
      repos = [ "alex/*" ];
    };
    agents.local = {
      secretHash = "…";
      repos = [ "alex/dolomite" ];
      permissions = [ "read" "push" "pulls" ];
    };
  };
}
```

Then:

1. **Make a secret per agent.** `nix run .#default -- gen-secret` prints a
   secret and its hash. The hash goes in `secretHash`; the secret goes to
   the agent. Use `secretFile` instead if you keep secrets in sops or agenix.
2. **Point your reverse proxy** at `127.0.0.1:8787` under its own host name,
   with TLS. Do not put a login page (Authelia forward-auth) in front of it:
   git, fj and MCP clients cannot answer one, and the link token or agent
   secret is the authentication. Turn off request-body size limits and
   buffering for that host. If the proxy logs request paths, path-form
   tokens end up in its log; log without paths there, or keep link lifetimes
   short.
3. **In Forgejo**, add each `agent-<name>` account as a collaborator with
   Write on the repositories it should reach, and protect `main`. The module
   creates the accounts and tokens; granting access stays your decision.
4. **For Claude's cloud sessions**, add the gateway's host name to the
   Network access allowlist in Claude's settings, so their sandboxes can
   reach it with git and fj. For MCP, add `https://GATEWAY/mcp/<agent secret>`
   as a custom connector (the secret rides in the URL for clients that can
   only store a URL), or `https://GATEWAY/mcp` with an
   `Authorization: Bearer <agent secret>` header where the client allows one.

`forgejoUrl` defaults to `http://127.0.0.1:<Forgejo's HTTP_PORT>`. The gateway
speaks plain HTTP to Forgejo and has no TLS code of its own, so both ends
stay on loopback. The systemd unit is confined to loopback addresses when
it listens on one.

Without NixOS, write the JSON config by hand (see `src/config/schema.rs` for
every key) and run `forge-gateway serve --config FILE`.

## Module options

| Option | Default | Meaning |
|---|---|---|
| `publicUrl` | required | Address agents use; links are built from it |
| `listenAddress`, `port` | `127.0.0.1`, `8787` | Where the gateway listens, plain HTTP |
| `forgejoUrl` | local Forgejo | Forgejo's HTTP address from this host |
| `agents.<name>.repos` | required | `owner/repo` or `owner/*` |
| `agents.<name>.secretHash` / `secretFile` | one required | The agent's secret |
| `agents.<name>.forgejoUser` | `agent-<name>` | Bot account |
| `agents.<name>.forgejoTokenFile` | provisioned | Bot token, if you manage it yourself |
| `agents.<name>.pushRefs` | `refs/heads/agents/<name>/*` | Refs a push may touch |
| `agents.<name>.permissions` | read, push, pulls, issues | Add `merge` to allow merging |
| `agents.<name>.defaultTtl`, `maxTtl`, `maxLinks` | 3600, 86400, 64 | Link lifetime and count |
| `adminSecretHash` / `adminSecretFile` | off | Enables `/admin/v1/links` to list and revoke all links |
| `provisionBots.enable` | off | Create bot accounts and tokens with `forgejo admin` |
| `limits` | see schema | Bundle, chunk and staging limits |

## MCP tools

`whoami`, `mint_link`, `list_links`, `revoke_link`, `list_repos`, `api`,
`bundle_upload_begin`, `bundle_upload_chunk`, `bundle_push`, `bundle_pull`,
`bundle_read`, `staged_delete`.

Bundles keep full history. Pushing one sends its packfile to Forgejo as an
ordinary push; pulling one is an ordinary fetch with a bundle header in
front. No git binary runs on the gateway. An existing branch only moves when
the bundle was built on its current tip, unless `allow_overwrite` is set.

## Tests

```nu
nix develop -c cargo test
```

runs 46 unit tests and 16 end-to-end tests. The end-to-end tests start a
throwaway Forgejo and drive the gateway with stock `git` and `fj`. Outside
the dev shell they need `FORGEJO_BIN` (and `FJ_BIN` for the fj test) and
report "skipped" without them.

```nu
nix flake check -L
```

runs the same suite inside the Nix sandbox against current Forgejo and
Forgejo LTS, and boots a NixOS VM with the module.

There is no `flake.lock` in the repository: it was written on a machine that
cannot reach GitHub. `nix flake lock` creates one. The VM check takes about
seven minutes without hardware virtualisation and far less with it.

## What was tested, and what was not

Tested, on 2026-12-24, with Forgejo 17.0.3 and Forgejo LTS 15.0.13, git
2.56.1, fj 0.7.0:

- Clone, fetch and push through both link forms; a 3 MiB push in chunked
  transfer; refusal of pushes to `main`, to another agent's namespace and to
  tags; whole-push refusal when one ref is outside; force-push and delete
  inside the namespace.
- AGit pull requests by push, opened and updated.
- The API allowlist, including refusal of file, branch and repository
  writes, and that a smuggled `?token=` is dropped.
- `fj` with a credential-form link and no stored key: whoami, repo view,
  issue create, and repo detection inside a clone.
- Bundle push (full, incremental, overwrite rule, pull request) and bundle
  pull (full, incremental), with SHA-1 and SHA-256 repositories.
- All MCP tools over raw JSON-RPC, including a chunked upload and a chunked
  download. The official MCP client SDK (TypeScript, 1.32.3) connects with
  both the header and the secret-in-URL form, lists the tools and calls
  `whoami` and `mint_link`.
- Link scoping, expiry, revocation, persistence across a restart.
- The package builds with Nix, and the end-to-end suite passes inside the
  Nix build sandbox.
- The NixOS module, in a VM with Forgejo LTS: the bot account and token are
  created, the confined unit starts, a clone and push go through a minted
  link, `fj` works, links survive a restart, the admin revokes one.

Not tested:

- Claude's own connector, or any other agent product, as the MCP client.
  Whether Claude's custom connectors accept the secret-in-URL form is
  unchecked, and so is how large a tool argument they pass; bundle uploads
  are chunked for that reason.
- `flake.lock` and fetching nixpkgs from GitHub: the flake was evaluated and
  built here with nixpkgs supplied from the NixOS channel tarball.
- A reverse proxy in front, and anything over the public internet.
- Forgejo with branch protection, with Actions, or on a database other than
  sqlite.
- Load, many concurrent pushes, very large repositories.

Not built:

- Git LFS. LFS requests get a 404.
- OAuth for the MCP endpoint. It takes the agent secret only.
- Rewriting URLs in API responses. `clone_url` in Forgejo's JSON still names
  the forge itself, so `fj repo clone` will not work through a link; clone
  with git and the link.
- Rate limits and upstream timeouts.
- A Unix-socket connection to Forgejo.
- A licence. None has been chosen for this code.

Three Forgejo owner names are shadowed in the credential form because the
gateway uses them itself: `mcp`, `agent` and `admin`. The path form reaches
them.

## Layout

```
src/scope/     pure rules: permissions, repo and ref checks, API allowlist
src/state/     links (hashed tokens, one JSON file) and staged bundles
src/pktline/   git pkt-line framing
src/gitproxy/  smart-HTTP front, push inspection, refusals
src/apiproxy/  REST front
src/bundle/    bundle header, push and pull at protocol level
src/agentapi/  REST for agents and the admin
src/mcp/       MCP transport and tools
src/http/      server, router, upstream client
nix/           package, NixOS module, VM test
tests/it/      end-to-end tests against a real Forgejo
```
