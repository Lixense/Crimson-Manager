"""Run the official Python client against the isolated Rust + dashboard QA fixture."""
# /// script
# requires-python = ">=3.11"
# dependencies = ["mcp==2.4.1"]
# ///
import asyncio
import json
import sys

from mcp import Client, StdioServerParameters


async def run(exe, port, mode):
    settings = StdioServerParameters(command=exe, args=[port])
    async with Client(settings, mode=mode, read_timeout_seconds=30) as client:
        assert str(client.protocol_version) == ("2026-07-28" if mode == "auto" else "2025-11-25")
        names = {t.name for t in (await client.list_tools()).tools}
        assert len(names) == 12
        guides = (await client.list_resources()).resources
        assert (await client.read_resource(guides[0].uri)).contents[0].text.startswith("# Using Crimson")

        async def call(tool, **kw):
            result = await client.call_tool(tool, kw)
            return json.loads(result.content[0].text)

        assert (await call("account_status"))["account"]["plan"] == "Free Trial"
        assert (await call("usage_limits"))["usage"]["max_contexts"] == 2
        assert (await call("profiles_list"))["count"] == 0
        item = await call("profile_create", name="Storefront QA", locale="en-US", headless=True, avatar="frog")
        assert item["created"]
        assert (await call("profile_update", id=item["id"], avatar="fox", locale="fr-FR"))["updated"]
        page = await call("profiles_list", limit=10, search="store")
        assert page["count"] == 1 and page["profiles"][0]["avatar"] == "fox"
        assert page["profiles"][0]["locale"] == "fr-FR"
        assert (await call("sessions_list"))["running_profiles"] == []
        for denied in ("session_start", "session_stop"):
            assert (await call(denied, id=item["id"]))["error"] == "permission_denied"
        assert (await call("browser_install"))["error"] == "permission_denied"
        assert (await call("sdk_status"))["error"] == "configure_python_first"
        print("REVOKE", flush=True)
        assert (await asyncio.to_thread(sys.stdin.readline)).strip() == "REVOKED"
        assert (await call("profiles_list"))["error"] == "pairing_required"
        assert "guide" in await call("integration_guide")
        print("VERIFIED", flush=True)


if __name__ == "__main__":
    asyncio.run(run(*sys.argv[1:]))
