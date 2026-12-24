# Boots a NixOS VM with Forgejo and this module, lets the module create the
# bot account, then clones and pushes through a minted link.
{
  testers,
  module,
}:

let
  # A fixed secret is fine here: it only ever exists inside the test VM.
  agentSecret = "fga_only-for-the-vm-test-0000000000000000000";
  adminSecret = "fgadmin_only-for-the-vm-test-000000000000000";
in
testers.runNixOSTest {
  name = "forge-gateway";

  nodes.machine =
    { pkgs, config, ... }:
    {
      imports = [ module ];

      services.forgejo = {
        enable = true;
        settings = {
          server = {
            HTTP_ADDR = "127.0.0.1";
            DOMAIN = "localhost";
          };
          service.DISABLE_REGISTRATION = true;
        };
      };

      services.forge-gateway = {
        enable = true;
        publicUrl = "http://127.0.0.1:8787";
        provisionBots.enable = true;
        adminSecretHash = builtins.hashString "sha256" adminSecret;
        agents.tester = {
          secretHash = builtins.hashString "sha256" agentSecret;
          repos = [ "owner/*" ];
        };
      };

      environment.systemPackages = [
        pkgs.git
        pkgs.curl
        pkgs.forgejo-cli
        config.services.forgejo.package
      ];
      virtualisation.memorySize = 2048;
    };

  testScript = ''
    import json

    forgejo_admin = "su -l forgejo -c 'GITEA_WORK_DIR=/var/lib/forgejo forgejo admin user {}'"
    gw = "http://127.0.0.1:8787"

    machine.wait_for_unit("forgejo.service")
    machine.wait_for_open_port(3000)
    machine.wait_for_unit("forge-gateway-bots.service")
    machine.wait_for_unit("forge-gateway.service")
    machine.wait_for_open_port(8787)
    machine.succeed(f"curl -sf {gw}/healthz")

    with subtest("the module created the bot account and a private token file"):
        machine.succeed(forgejo_admin.format("list") + " | grep -w agent-tester")
        machine.succeed("test -s /var/lib/forge-gateway-bots/tester.token")
        machine.succeed('test "$(stat -c %a /var/lib/forge-gateway-bots)" = 700')
        machine.fail("su -s /bin/sh nobody -c 'cat /var/lib/forge-gateway-bots/tester.token'")

    with subtest("an owner, a repository, and the bot as collaborator"):
        machine.succeed(forgejo_admin.format(
            "create --admin --username owner --password ownerpass12345 --email owner@example.invalid --must-change-password=false"))
        token = machine.succeed(forgejo_admin.format(
            "generate-access-token --username owner --token-name t --scopes all --raw")).strip().splitlines()[-1]
        api = f"curl -sf -H 'Authorization: token {token}' -H 'Content-Type: application/json' http://127.0.0.1:3000/api/v1"
        machine.succeed(api + """/user/repos -d '{"name":"demo","auto_init":true,"default_branch":"main","private":true}'""")
        machine.succeed(api + """/repos/owner/demo/collaborators/agent-tester -X PUT -d '{"permission":"write"}'""")

    with subtest("mint a link and use it with git"):
        link = json.loads(machine.succeed(
            f"curl -sf -X POST {gw}/agent/v1/links -H 'Authorization: Bearer ${agentSecret}' -d '{{}}'"))
        tok = link["token"]
        machine.succeed(f"git clone {gw}/c/{tok}/owner/demo.git /tmp/demo")
        machine.succeed(
            "cd /tmp/demo && git -c user.name=t -c user.email=t@example.invalid commit --allow-empty -m from-the-vm"
            " && git push origin HEAD:refs/heads/agents/tester/x")
        machine.fail("cd /tmp/demo && git push origin HEAD:refs/heads/main")
        machine.succeed(api + "/repos/owner/demo/branches | grep -F agents/tester/x")

    with subtest("fj with the credential-form link and no key"):
        machine.succeed(f"fj -H http://link:{tok}@127.0.0.1:8787 repo view owner/demo | grep -F owner/demo")

    with subtest("links survive a restart; the admin can revoke them"):
        machine.succeed("systemctl restart forge-gateway.service")
        machine.wait_for_open_port(8787)
        machine.succeed(f"git ls-remote {gw}/c/{tok}/owner/demo.git")
        machine.succeed(
            f"curl -sf -X DELETE {gw}/admin/v1/links/{link['id']} -H 'Authorization: Bearer ${adminSecret}'")
        machine.fail(f"git ls-remote {gw}/c/{tok}/owner/demo.git")

    with subtest("the service is confined"):
        machine.succeed("systemctl show forge-gateway.service -p User | grep -F forge-gateway")
        machine.succeed('test "$(stat -c %a /var/lib/forge-gateway)" = 700')
        # Loopback only: the unit may not reach other addresses.
        machine.succeed("systemctl show forge-gateway.service -p IPAddressDeny | grep -F '0.0.0.0/0'")
  '';
}
