-- tablecli for Rex: open a database from the command palette, and keep your
-- saved connections in a pane of their own.
--
-- Install: keep this file and tablecli_block.lua together, and load this one
-- from your Rex config (~/.config/rex/init.lua):
--
--     dofile("/path/to/tablecli/contrib/rex/tablecli.lua")
--
-- then run `rex config reload`. To change the defaults, set this before the
-- dofile:
--
--     tablecli_rex = { program = "/opt/homebrew/bin/tablecli", key = false }
--
-- It adds two actions to the command palette:
--
--   tablecli: Open Database…     pick a saved connection, or type a file or
--                                a URL; it opens in a new tab (shift+cmd+b)
--   tablecli: Connections Pane   show or hide the connections pane beside
--                                the focused block (Rex Server 1.1 or later)
--
-- Needs a tablecli that has `tablecli --connections` (releases after 0.3.3). Nothing here
-- reads a password: connections are listed by name, adapter and environment
-- only, and tablecli asks for what it needs.

local options = type(tablecli_rex) == "table" and tablecli_rex or {}
local PROGRAM = options.program or "tablecli"
local KEY = options.key == nil and "shift+cmd+b" or options.key

local TERMINAL = "com.superlogical.terminal.shell"
-- The block tablecli_block.lua declares, and the label of its pane.
local BLOCK = "io.github.tablecli.connections"
local LABEL = "tablecli-connections"
-- The pane's share of the tab's width.
local WIDTH = 0.28

-- This file's folder: tablecli_block.lua sits next to it.
local here = debug.getinfo(1, "S").source:gsub("^@", ""):match("^(.*)/[^/]*$") or "."

-- Rex finds a plugin's module through package.path. rex.plugin came with 1.1.
if rex.plugin then
  local path = package.path
  package.path = here .. "/?.lua;" .. path
  rex.plugin({ name = "io.github.tablecli", module = "tablecli_block", settings = { program = PROGRAM } })
  package.path = path
end

-- ── Open Database… ──────────────────────────────────────────────────────────

local function decode(text)
  local ok, list = pcall(rex.json.decode, text)
  if ok and type(list) == "table" then return list end
  return nil
end

-- The saved connections, as picker items. Empty when tablecli can't be run
-- or has none: the picker still takes a typed file or URL.
local function saved_connections()
  local argv = { PROGRAM, "--connections", "--format", "json" }
  local list
  local r = rex.exec(argv, { timeout = 5, stderr = false })
  if r ~= nil and r.ok then
    list = decode(r.stdout)
  else
    -- Rex's own PATH may not have what the shell's has (Homebrew, Nix).
    local s = rex.exec.session(argv, { timeout = 5 })
    if s ~= nil and s.ok then list = decode(s.output) end
  end
  local items = {}
  for _, c in ipairs(list or {}) do
    if type(c) == "table" and type(c.name) == "string" then
      local subtitle = type(c.adapter) == "string" and c.adapter or ""
      if type(c.environment) == "string" and c.environment ~= "" then
        subtitle = subtitle .. " · " .. c.environment
      end
      items[#items + 1] = { id = c.name, title = c.name, subtitle = subtitle, icon = "database" }
    end
  end
  return items
end

rex.action({
  name = "tablecli_open",
  title = "tablecli: Open Database…",
  description = "Open a saved connection, a file or a database URL in tablecli, in a new tab.",
  category = "tablecli",
  keywords = "sql database db postgres mysql sqlite duckdb mongodb",
  args = { target = "string?" },
  run = function(_, args)
    local target = args.target
    if target == nil then
      local choice = rex.ui.pick({
        title = "Open database",
        placeholder = "A saved connection, a file or a URL",
        items = saved_connections(),
        allow_other = true,
        confirm = "Open",
      })
      if choice == nil then return end
      -- A typed value comes back as { text = … }, a picked one as its id.
      target = type(choice) == "table" and (choice.text or choice.id) or choice
    end
    if type(target) ~= "string" or target == "" then return end
    local w, err = rex.session.new_window({
      layout = rex.layout.block({
        flavor = TERMINAL,
        label = "tablecli",
        options = { command = { PROGRAM, target } },
      }),
    })
    if w == nil then error(err or "tablecli: could not open a tab", 0) end
    return { window_id = w.window_id }
  end,
})

if KEY then rex.bind(KEY, "tablecli_open") end

-- ── Connections Pane ────────────────────────────────────────────────────────

-- Whether this session's server offers the pane: not a Rex without plugins,
-- nor another machine whose config doesn't load this file.
local function pane_available()
  local reply = rex.call("block_creator.list", {})
  if type(reply) ~= "table" then return false end
  for _, creator in ipairs(reply.creators or {}) do
    if creator.availability == nil then
      for _, flavor in ipairs(creator.flavors or {}) do
        if flavor.flavor == BLOCK then return true end
      end
    end
  end
  return false
end

-- The blocks of the tab that holds `block_id`, or nil.
local function tab_blocks(view, block_id)
  for _, window in ipairs(view.windows or {}) do
    local all, found = {}, false
    for _, layer in ipairs(window.layers or {}) do
      for _, block in ipairs(layer.blocks or {}) do
        all[#all + 1] = block
        found = found or block.block_id == block_id
      end
    end
    if found then return all end
  end
  return nil
end

rex.action({
  name = "tablecli_connections",
  title = "tablecli: Connections Pane",
  description = "Show or hide your saved tablecli connections beside the focused block.",
  category = "tablecli",
  keywords = "sql database db connections pane sidebar",
  run = function(ctx)
    local view = rex.call("session.view", { session_id = ctx.session_id })
    local blocks = tab_blocks(view, ctx.block_id)
    if not blocks then error("tablecli: no tab holds the focused block", 0) end
    local closed = 0
    for _, block in ipairs(blocks) do
      if block.label == LABEL then
        rex.call("block.close", { session_id = ctx.session_id, block_id = block.block_id })
        closed = closed + 1
      end
    end
    if closed > 0 then return { closed = closed } end
    if not pane_available() then
      error("tablecli: the connections pane needs Rex Server 1.1 or later; use tablecli: Open Database…", 0)
    end
    local opened = rex.call("session.new_split", {
      session_id = ctx.session_id,
      anchor_id = ctx.block_id,
      direction = "horizontal",
      side = "before",
      ratio = WIDTH,
      focus = true,
      layout = { block = { flavor = BLOCK, label = LABEL } },
    })
    return { opened = opened.block_ids and opened.block_ids[1] }
  end,
})
