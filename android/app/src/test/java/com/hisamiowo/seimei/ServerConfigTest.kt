package com.hisamiowo.seimei

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

class ServerConfigTest {
  @Test
  fun untouchedAgentUsageCommandArrayAndMissingDefaultsSurvive() {
    val cfg =
      JSONObject(
        """
        {
          "server": {"name": "seimei", "port": 8417, "origin": "http://localhost:8417", "web": true, "adb": 5590},
          "agents": {"foo": {"command": "foo", "usage_command": ["sh", "-c", "echo hi world"]}}
        }
        """.trimIndent()
      )
    val draft = parseDraft(cfg)
    val saved =
      buildPayload(draft + ("server.name" to "renamed"), cfg).getOrThrow().getJSONObject("config")
    assertEquals("renamed", saved.getJSONObject("server").getString("name"))
    val foo = saved.getJSONObject("agents").getJSONObject("foo")
    val argv = foo.getJSONArray("usage_command")
    assertEquals(3, argv.length())
    assertEquals("sh", argv.getString(0))
    assertEquals("-c", argv.getString(1))
    assertEquals("echo hi world", argv.getString(2))
    assertEquals("foo", foo.getString("command"))
    assertFalse(foo.has("protocol"))
    assertFalse(foo.has("models"))
    assertFalse(foo.has("efforts"))
  }

  @Test
  fun editedAgentFieldKeepsOriginalArraysAndUntouchedEntries() {
    val cfg =
      JSONObject(
        """
        {
          "agents": {
            "foo": {
              "label": "", "command": "foo", "args": [], "protocol": "acp", "model": "",
              "models": [], "efforts": [], "default_effort": "", "usage": true,
              "usage_command": ["sh", "-c", "echo hi world"]
            },
            "bar": {"command": "bar", "usage_command": ["/bin/echo", "x y"]}
          }
        }
        """.trimIndent()
      )
    val draft = parseDraft(cfg)
    val saved = buildPayload(draft + ("agents.foo.label" to "Foo"), cfg).getOrThrow().getJSONObject("config")
    val agents = saved.getJSONObject("agents")
    val foo = agents.getJSONObject("foo")
    assertEquals("Foo", foo.getString("label"))
    assertEquals("echo hi world", foo.getJSONArray("usage_command").getString(2))
    assertFalse(foo.has("protocol"))
    assertFalse(foo.has("models"))
    assertFalse(foo.has("efforts"))
    val bar = agents.getJSONObject("bar")
    assertEquals("x y", bar.getJSONArray("usage_command").getString(1))
    assertFalse(bar.has("protocol"))
  }
}
