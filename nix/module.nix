{
  config,
  lib,
  pkgs,
  ...
}:

let
  inherit (lib)
    mkEnableOption
    mkIf
    mkOption
    types
    ;

  cfg = config.services.forge-gateway;
  forgejo = config.services.forgejo;

  credentialsDir = "/run/credentials/forge-gateway.service";
  botStateDir = "/var/lib/forge-gateway-bots";

  # Secrets reach the service as systemd credentials, so the files
  # themselves can stay root-only (sops-nix, agenix, or the bot tokens this
  # module provisions).
  tokenSource = name: agent: if agent.forgejoTokenFile != null then agent.forgejoTokenFile else "${botStateDir}/${name}.token";

  credentials =
    lib.concatLists (
      lib.mapAttrsToList (
        name: agent:
        [ "token-${name}:${tokenSource name agent}" ]
        ++ lib.optional (agent.secretFile != null) "secret-${name}:${agent.secretFile}"
      ) cfg.agents
    )
    ++ lib.optional (cfg.adminSecretFile != null) "admin-secret:${cfg.adminSecretFile}";

  agentJson =
    name: agent:
    {
      forgejo_user = agent.forgejoUser;
      forgejo_token_file = "${credentialsDir}/token-${name}";
      repos = agent.repos;
      permissions = agent.permissions;
      default_ttl_secs = agent.defaultTtl;
      max_ttl_secs = agent.maxTtl;
      max_links = agent.maxLinks;
    }
    // lib.optionalAttrs (agent.pushRefs != null) { push_refs = agent.pushRefs; }
    // lib.optionalAttrs (agent.secretHash != null) { secret_hash = agent.secretHash; }
    // lib.optionalAttrs (agent.secretFile != null) { secret_file = "${credentialsDir}/secret-${name}"; };

  configFile = (pkgs.formats.json { }).generate "forge-gateway.json" (
    {
      listen = "${cfg.listenAddress}:${toString cfg.port}";
      public_url = cfg.publicUrl;
      forgejo_url = cfg.forgejoUrl;
      state_dir = "/var/lib/forge-gateway";
      limits = cfg.limits;
      agents = lib.mapAttrs agentJson cfg.agents;
    }
    // lib.optionalAttrs (cfg.adminSecretHash != null) { admin_secret_hash = cfg.adminSecretHash; }
    // lib.optionalAttrs (cfg.adminSecretFile != null) { admin_secret_file = "${credentialsDir}/admin-secret"; }
  );

  loopback = builtins.elem cfg.listenAddress [
    "127.0.0.1"
    "::1"
    "localhost"
  ];

  agentModule =
    { name, ... }:
    {
      options = {
        forgejoUser = mkOption {
          type = types.str;
          default = "agent-${name}";
          description = "Forgejo account this agent acts as. One bot account per agent.";
        };
        forgejoTokenFile = mkOption {
          type = types.nullOr types.path;
          default = null;
          description = ''
            File holding the bot account's Forgejo access token. Leave null
            with {option}`services.forge-gateway.provisionBots.enable` to
            have the account and token created for you.
          '';
        };
        secretHash = mkOption {
          type = types.nullOr types.str;
          default = null;
          example = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
          description = ''
            SHA-256 of the agent's secret, as printed by
            `forge-gateway gen-secret`. Only the hash enters the Nix store.
          '';
        };
        secretFile = mkOption {
          type = types.nullOr types.path;
          default = null;
          description = "File holding the agent's secret itself, as an alternative to {option}`secretHash`.";
        };
        repos = mkOption {
          type = types.listOf types.str;
          example = [
            "alex/dolomite"
            "paranoia/*"
          ];
          description = "Repositories the agent may touch: `owner/repo` or `owner/*`.";
        };
        pushRefs = mkOption {
          type = types.nullOr (types.listOf types.str);
          default = null;
          defaultText = lib.literalExpression ''[ "refs/heads/agents/<name>/*" ]'';
          description = "Refs a push may create, move or delete.";
        };
        permissions = mkOption {
          type = types.listOf (
            types.enum [
              "read"
              "push"
              "pulls"
              "issues"
              "merge"
            ]
          );
          default = [
            "read"
            "push"
            "pulls"
            "issues"
          ];
          description = "What the agent may do. `merge` lets it merge pull requests and is off unless listed.";
        };
        defaultTtl = mkOption {
          type = types.ints.positive;
          default = 3600;
          description = "Lifetime of a link, in seconds, when the agent does not ask for one.";
        };
        maxTtl = mkOption {
          type = types.ints.positive;
          default = 86400;
          description = "Longest lifetime an agent may ask for, in seconds.";
        };
        maxLinks = mkOption {
          type = types.ints.positive;
          default = 64;
          description = "How many live links the agent may hold at once.";
        };
      };
    };
in
{
  options.services.forge-gateway = {
    enable = mkEnableOption "forge-gateway, agent access to a private Forgejo";

    package = mkOption {
      type = types.package;
      default = pkgs.callPackage ./package.nix { };
      defaultText = lib.literalExpression "pkgs.callPackage ./package.nix { }";
      description = "The forge-gateway package.";
    };

    listenAddress = mkOption {
      type = types.str;
      default = "127.0.0.1";
      description = "Address to listen on, plain HTTP. Keep it on loopback and put your TLS reverse proxy in front.";
    };

    port = mkOption {
      type = types.port;
      default = 8787;
      description = "Port to listen on.";
    };

    publicUrl = mkOption {
      type = types.str;
      example = "https://git-gw.example.org";
      description = "The address agents reach the gateway at. Links are built from it.";
    };

    forgejoUrl = mkOption {
      type = types.str;
      default = "http://127.0.0.1:${toString forgejo.settings.server.HTTP_PORT}";
      defaultText = lib.literalExpression ''"http://127.0.0.1:''${toString config.services.forgejo.settings.server.HTTP_PORT}"'';
      description = "Forgejo's own HTTP address as seen from this host. Plain HTTP only.";
    };

    adminSecretHash = mkOption {
      type = types.nullOr types.str;
      default = null;
      description = "SHA-256 of an admin secret that may list and revoke every agent's links. Leave null to turn the admin API off.";
    };

    adminSecretFile = mkOption {
      type = types.nullOr types.path;
      default = null;
      description = "File holding the admin secret, as an alternative to {option}`adminSecretHash`.";
    };

    limits = mkOption {
      type = types.attrsOf types.ints.unsigned;
      default = { };
      example = {
        max_bundle_bytes = 536870912;
        staging_ttl_secs = 1800;
      };
      description = "Overrides for the gateway's size and time limits. See the README for the keys.";
    };

    agents = mkOption {
      type = types.attrsOf (types.submodule agentModule);
      default = { };
      description = "Agents, by name. Names use lowercase letters, digits, `-` and `_`.";
    };

    provisionBots = {
      enable = mkEnableOption ''
        creating each agent's Forgejo bot account and access token with
        `forgejo admin`, for agents that set no
        {option}`forgejoTokenFile`. Needs {option}`services.forgejo.enable`
        on this host. Granting the bot access to repositories stays a manual
        step in Forgejo
      '';
      emailDomain = mkOption {
        type = types.str;
        default = "bots.invalid";
        description = "Domain for the bot accounts' placeholder e-mail addresses.";
      };
      tokenScopes = mkOption {
        type = types.str;
        default = "write:repository,write:issue,read:user";
        description = "Scopes of the generated access tokens.";
      };
    };
  };

  config = mkIf cfg.enable {
    assertions =
      [
        {
          assertion = cfg.agents != { };
          message = "services.forge-gateway.agents is empty; declare at least one agent.";
        }
        {
          assertion = !(cfg.adminSecretHash != null && cfg.adminSecretFile != null);
          message = "services.forge-gateway: set adminSecretHash or adminSecretFile, not both.";
        }
        {
          assertion = cfg.provisionBots.enable -> forgejo.enable;
          message = "services.forge-gateway.provisionBots needs services.forgejo.enable on the same host.";
        }
      ]
      ++ lib.concatLists (
        lib.mapAttrsToList (name: agent: [
          {
            assertion = (agent.secretHash != null) != (agent.secretFile != null);
            message = "services.forge-gateway.agents.${name}: set exactly one of secretHash and secretFile.";
          }
          {
            assertion = agent.forgejoTokenFile != null || cfg.provisionBots.enable;
            message = "services.forge-gateway.agents.${name}: set forgejoTokenFile, or enable provisionBots.";
          }
        ]) cfg.agents
      );

    users.users.forge-gateway = {
      isSystemUser = true;
      group = "forge-gateway";
    };
    users.groups.forge-gateway = { };

    systemd.services.forge-gateway-bots = mkIf cfg.provisionBots.enable {
      description = "Create Forgejo bot accounts and tokens for forge-gateway";
      after = [ "forgejo.service" ];
      requires = [ "forgejo.service" ];
      before = [ "forge-gateway.service" ];
      wantedBy = [ "multi-user.target" ];
      path = [
        forgejo.package
        pkgs.git
        pkgs.coreutils
        pkgs.gnugrep
        pkgs.gawk
      ];
      environment = {
        HOME = forgejo.stateDir;
        FORGEJO_WORK_DIR = forgejo.stateDir;
        GITEA_WORK_DIR = forgejo.stateDir;
      };
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        User = forgejo.user;
        Group = forgejo.group;
        StateDirectory = "forge-gateway-bots";
        StateDirectoryMode = "0700";
        UMask = "0077";
        WorkingDirectory = forgejo.stateDir;
      };
      script =
        let
          admin = "forgejo --work-path ${lib.escapeShellArg forgejo.stateDir} --config ${lib.escapeShellArg "${forgejo.customDir}/conf/app.ini"} admin";
          provision = name: agent: ''
            user=${lib.escapeShellArg agent.forgejoUser}
            token_file=${lib.escapeShellArg "${botStateDir}/${name}.token"}
            if ! ${admin} user list | awk 'NR > 1 { print $2 }' | grep -qxF -- "$user"; then
              ${admin} user create --username "$user" --email "$user@${cfg.provisionBots.emailDomain}" \
                --random-password --must-change-password=false > /dev/null
              echo "created Forgejo account $user"
            fi
            if [ ! -s "$token_file" ]; then
              ${admin} user generate-access-token --username "$user" \
                --token-name "forge-gateway-$(date +%s)" \
                --scopes ${lib.escapeShellArg cfg.provisionBots.tokenScopes} --raw | tail -n 1 > "$token_file.new"
              test -s "$token_file.new"
              mv "$token_file.new" "$token_file"
              echo "issued a Forgejo access token for $user"
            fi
          '';
        in
        ''
          set -eu
          ${lib.concatStrings (
            lib.mapAttrsToList provision (lib.filterAttrs (_: a: a.forgejoTokenFile == null) cfg.agents)
          )}
        '';
    };

    systemd.services.forge-gateway = {
      description = "forge-gateway: agent access to Forgejo";
      wantedBy = [ "multi-user.target" ];
      after = [ "network.target" ] ++ lib.optional cfg.provisionBots.enable "forge-gateway-bots.service";
      requires = lib.optional cfg.provisionBots.enable "forge-gateway-bots.service";
      restartTriggers = [ configFile ];
      serviceConfig =
        {
          ExecStartPre = "${cfg.package}/bin/forge-gateway check --config ${configFile}";
          ExecStart = "${cfg.package}/bin/forge-gateway serve --config ${configFile}";
          User = "forge-gateway";
          Group = "forge-gateway";
          StateDirectory = "forge-gateway";
          StateDirectoryMode = "0700";
          LoadCredential = credentials;
          Restart = "on-failure";
          RestartSec = 2;

          # The gateway needs the network and its state directory, nothing else.
          UMask = "0077";
          NoNewPrivileges = true;
          CapabilityBoundingSet = "";
          AmbientCapabilities = "";
          ProtectSystem = "strict";
          ProtectHome = true;
          PrivateTmp = true;
          PrivateDevices = true;
          PrivateUsers = true;
          ProtectClock = true;
          ProtectControlGroups = true;
          ProtectHostname = true;
          ProtectKernelLogs = true;
          ProtectKernelModules = true;
          ProtectKernelTunables = true;
          ProtectProc = "invisible";
          ProcSubset = "pid";
          RestrictAddressFamilies = [
            "AF_INET"
            "AF_INET6"
          ];
          RestrictNamespaces = true;
          RestrictRealtime = true;
          RestrictSUIDSGID = true;
          LockPersonality = true;
          MemoryDenyWriteExecute = true;
          SystemCallArchitectures = "native";
          SystemCallFilter = [
            "@system-service"
            "~@privileged"
            "~@resources"
          ];
        }
        // lib.optionalAttrs loopback {
          # Listening on loopback behind a reverse proxy and talking to a
          # local Forgejo: no other address is ever needed.
          IPAddressDeny = "any";
          IPAddressAllow = "localhost";
        };
    };
  };
}
