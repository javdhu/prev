-- Rex init.lua helper for `prev`: press Cmd+Shift+V (or command palette) to open
-- the existing file path nearest the cursor in the singleton side-by-side Preview pane.
--
-- Usage in ~/.config/rex/init.lua:
--   require("prev").setup{ key = "shift+cmd+v" }

local M = {
  bin = os.getenv("HOME") .. "/.local/bin/prev",
}

local T = "com.superlogical.terminal"

local function cwd_of(block)
  local p = rex.block.call(T, "process", { block_id = block })
  if p then
    local fg = p.foreground or p.child or {}
    if fg.cwd then return fg.cwd end
  end
  local d = rex.block.call(T, "pwd", { block_id = block })
  if d and d.pwd then
    return (d.pwd:gsub("^file://[^/]*", ""))
  end
end

local function exists(path)
  local f = io.open(path, "r")
  if f then f:close(); return true end
  return false
end

local function clean_token(tok)
  return (tok:gsub("^[`'\"%(%[]+", ""):gsub("[`'\"%)%],;%.]+$", ""))
end

local function strip_line_suffix(tok)
  return (tok:gsub(":L?%d+%-L?%d+$", ""):gsub(":L?%d+$", ""))
end

local function resolve(raw, cwd)
  local base = strip_line_suffix(raw)
  local p = base
  if p:match("^file://") then
    p = p:gsub("^file://[^/]*", "")
  end
  if p:sub(1, 2) == "~/" then
    p = os.getenv("HOME") .. p:sub(2)
  elseif p:sub(1, 1) ~= "/" then
    if not cwd then return nil end
    p = cwd .. "/" .. p:gsub("^%./", "")
  end
  if exists(p) then
    local suffix = raw:sub(#base + 1)
    return p .. suffix
  end
end

local function find_nearest_path(ctx)
  if not ctx or not ctx.block_id then return nil end
  local cwd = cwd_of(ctx.block_id)
  local fmt = rex.block.call(T, "format", { block_id = ctx.block_id, format = "plain", trim = true })
  local text = fmt and (fmt.text or fmt.content) or ""
  local lines = {}
  for line in (text .. "\n"):gmatch("(.-)\n") do
    lines[#lines + 1] = line
  end
  -- Scan bottom-up (most recent agent/shell output wins)
  for i = #lines, 1, -1 do
    local line = lines[i]
    local last_match
    for tok in line:gmatch("([%w%._%-%+~/:@%%]+)") do
      local c = clean_token(tok)
      if c:find("[/.]") and #c >= 3 then
        local r = resolve(c, cwd)
        if r then last_match = r end
      end
    end
    if last_match then return last_match end
  end
end

function M.setup(opts)
  opts = opts or {}
  local bin = opts.bin or M.bin

  rex.action{
    name = "prev_open_nearest",
    title = "Preview: Open File Near Cursor",
    category = "Preview",
    keywords = "prev preview file image pdf markdown quick look side by side",
    run = function(ctx)
      local target = find_nearest_path(ctx)
      if not target then return end
      local cmd = { "/usr/bin/env", "REX_BLOCK=" .. tostring(ctx.block_id), bin, target }
      rex.exec(cmd, { timeout = 10 })
    end,
  }

  if opts.key ~= false then
    rex.bind(opts.key or "shift+cmd+v", "prev_open_nearest")
  end
end

return M
