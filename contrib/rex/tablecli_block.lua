-- The tablecli connections pane for Rex: your saved connections in a block
-- Rex draws itself. Enter opens the selected one in tablecli, in a new tab.
--
-- Needs Rex Server 1.1 or later, whose Lua block API is experimental.
-- tablecli.lua declares this file as a plugin; Rex runs it in a process of
-- its own. Nothing here reads a password: `tablecli --connections` lists
-- names, adapters and environments only.

local PROGRAM = (rex.settings or {}).program or "tablecli"
local TERMINAL = "com.superlogical.terminal.shell"

local Connections = rex.block_type({
  name = "io.github.tablecli.connections",
  title = "tablecli Connections",
  description = "Your saved tablecli connections. Enter opens one in a new tab.",
})

local bold = rex.tui.style({ bold = true })
local dim = rex.tui.style({ fg = "bright_black" })
local selected = rex.tui.style({ reverse = true })
local problem_style = rex.tui.style({ fg = "red" })
-- One colour per environment, as tablecli's own badges.
local ENVIRONMENTS = {
  prod = rex.tui.style({ fg = "red", bold = true }),
  staging = rex.tui.style({ fg = "yellow" }),
  dev = rex.tui.style({ fg = "green" }),
}

-- Characters, not bytes: names can hold any UTF-8.
local function width(text)
  local _, n = text:gsub("[^\128-\191]", "")
  return n
end

local function pad(text, to)
  return text .. string.rep(" ", math.max(to - width(text), 0))
end

-- `text` as rows of at most `to` characters, broken between words; a word
-- longer than a row (a path) is cut.
local function wrap(text, to)
  to = math.max(to, 1)
  local rows, row = {}, ""
  for word in text:gmatch("%S+") do
    while width(word) > to do
      if row ~= "" then rows[#rows + 1] = row; row = "" end
      local head = word:match("^" .. string.rep(".[\128-\191]*", to))
      rows[#rows + 1] = head
      word = word:sub(#head + 1)
    end
    if row == "" then
      row = word
    elseif width(row) + 1 + width(word) <= to then
      row = row .. " " .. word
    else
      rows[#rows + 1] = row
      row = word
    end
  end
  if row ~= "" then rows[#rows + 1] = row end
  return rows
end

-- ── The list ────────────────────────────────────────────────────────────────

-- Your login shell's PATH: the server's own may lack Homebrew or Nix.
-- Rex may still be reading it just after it starts, so this waits a little.
local function login_path()
  local path = rex.exec.login_path()
  local waited = 0
  while not path and waited < 5 do
    rex.sleep(0.25)
    waited = waited + 0.25
    path = rex.exec.login_path()
  end
  return path
end

-- Runs `tablecli --connections` and gives its list, or nil and why not.
local function list_connections()
  local out, complaint = "", ""
  local handle, err = rex.exec.start({ PROGRAM, "--connections", "--format", "json" }, {
    timeout = 10,
    env = { PATH = login_path() },
    stdout = function(piece) out = out .. piece end,
    stderr = function(piece) complaint = (complaint .. piece):sub(-500) end,
  })
  if not handle then return nil, "can't run " .. PROGRAM .. ": " .. tostring(err) end
  local result = handle:wait()
  if not (result and result.ok) then
    local line = complaint:match("[^\n]+")
    if line and line:find("--connections", 1, true) then
      return nil, "this tablecli is too old to list connections (needs a release after 0.3.3)"
    end
    return nil, line or (PROGRAM .. " --connections failed")
  end
  local ok, list = pcall(rex.json.decode, out)
  if not ok or type(list) ~= "table" then return nil, "unexpected output from " .. PROGRAM end
  local items = {}
  for _, c in ipairs(list) do
    if type(c) == "table" and type(c.name) == "string" then
      items[#items + 1] = {
        name = c.name,
        adapter = type(c.adapter) == "string" and c.adapter or "",
        environment = type(c.environment) == "string" and c.environment or "",
      }
    end
  end
  return items
end

local function clamp(self)
  local n = #(self.items or {})
  local row = self.state.row or 1
  if row > n then row = n end
  if row < 1 then row = 1 end
  self.state.row = row
end

local function refresh(self)
  if self.loading then return end
  self.loading = true
  self:redraw()
  self:after(0, function(block)
    local items, why = list_connections()
    block.loading = nil
    block.items, block.problem = items or {}, why
    clamp(block)
    block:redraw()
  end)
end

-- Opens `target` (a saved connection's name, a file or a URL) in a new tab.
local function open(self, target)
  if type(target) ~= "string" or target == "" then return end
  self:after(0, function(block)
    local _, err = rex.session.new_window({
      layout = { block = { flavor = TERMINAL, label = "tablecli", options = { command = { PROGRAM, target } } } },
    })
    block.problem = err and ("can't open a tab: " .. tostring(err)) or nil
    block:redraw()
  end)
end

local function move(self, by)
  self.state.row = (self.state.row or 1) + by
  clamp(self)
  self:redraw()
end

-- ── Block ───────────────────────────────────────────────────────────────────

function Connections:create()
  refresh(self)
end

-- The widest that fits.
local HINTS = {
  " enter open · o file or URL · r refresh · q close",
  " enter open · o other · r refresh",
  " enter · o · r · q",
}

function Connections:draw(frame)
  local items = self.items or {}
  self.height = frame.height
  frame:print(1, 1, bold(" tablecli"), dim(self.loading and "  loading…" or (self.problem and "" or ("  " .. #items .. " saved"))))
  local y = 3
  if self.problem then
    for _, row in ipairs(wrap(self.problem, frame.width - 2)) do
      if y < frame.height then frame:print(1, y, " ", problem_style(row)) end
      y = y + 1
    end
    y = y + 1
  end
  if #items == 0 and not self.loading and not self.problem then
    frame:print(1, y, dim(" No saved connections yet. Save one in tablecli,"))
    frame:print(1, y + 1, dim(" or press o to open a file or a URL."))
  end
  -- The rows that fit between the title and the hints, around the selection.
  local room = math.max(frame.height - y, 1)
  local row = self.state.row or 1
  local first = math.max(1, math.min(row - math.floor(room / 2), #items - room + 1))
  self.first, self.top = first, y
  local wide, adapters = 0, 0
  for _, item in ipairs(items) do
    wide = math.max(wide, width(item.name))
    adapters = math.max(adapters, width(item.adapter))
  end
  for i = first, math.min(#items, first + room - 1) do
    local item = items[i]
    local name = " " .. pad(item.name, wide + 2)
    local environment = ENVIRONMENTS[item.environment] or dim
    frame:print(1, y, i == row and selected(name) or name, dim(pad(item.adapter, adapters + 2)),
      environment(item.environment))
    y = y + 1
  end
  if frame.height >= 3 then
    local hints = HINTS[#HINTS]
    for _, text in ipairs(HINTS) do
      if width(text) <= frame.width then hints = text; break end
    end
    frame:print(1, frame.height, dim(hints))
  end
end

-- ── Input ───────────────────────────────────────────────────────────────────

local function open_selected(self)
  local item = (self.items or {})[self.state.row or 1]
  if item then open(self, item.name) end
end

Connections.keys.j = function(self) move(self, 1) end
Connections.keys.down = Connections.keys.j
Connections.keys.k = function(self) move(self, -1) end
Connections.keys.up = Connections.keys.k
Connections.keys.g = function(self) move(self, -math.huge) end
Connections.keys["shift+g"] = function(self) move(self, math.huge) end
Connections.keys.enter = open_selected
Connections.keys.r = refresh
Connections.keys.q = function(self) self:close() end
Connections.keys["ctrl+c"] = Connections.keys.q
Connections.keys.o = function(self)
  local text = self:input({ title = "Open a file or URL" })
  if text then open(self, text) end
end

Connections.on.mouse = function(self, event)
  if event.kind == "wheel" then
    if event.dy and event.dy ~= 0 then move(self, event.dy > 0 and 1 or -1) end
  elseif event.kind == "press" and event.button == "left" and self.top then
    local i = self.first + event.y - self.top
    if i >= 1 and i <= #(self.items or {}) and event.y < (self.height or 0) then
      -- A click selects; a click on the selected row opens it.
      if i == self.state.row then open_selected(self) else self.state.row = i; self:redraw() end
    end
  end
end

-- ── Methods ─────────────────────────────────────────────────────────────────
-- For `rex block call`, other blocks and the command palette.

Connections.methods.refresh = {
  title = "Refresh tablecli Connections",
  description = "Read the saved connections again.",
  run = function(self)
    refresh(self)
    return { ok = true }
  end,
}
Connections.methods.open = {
  description = "Open a saved connection by name, a file or a URL in tablecli, in a new tab.",
  args = { target = "string" },
  run = function(self, args)
    open(self, args.target)
    return { ok = true }
  end,
}
