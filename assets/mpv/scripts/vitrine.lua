-- Vitrine's player overlay. Talks to the app with script messages; the app publishes user-data/vitrine.
local mp = require 'mp'
local assdraw = require 'mp.assdraw'

local INK, DIM, WALL, GLASS = 'E8ECE6', '9AA08D', '13140D', 'BFD68F' -- BGR
local accent = GLASS
local DISPLAY, TEXT = 'Bahnschrift', 'Bahnschrift'

local ov = mp.create_osd_overlay('ass-events')
local W, H, S = 1280, 720, 1
local mx, my, inside = -1, -1, false
local visible, last_move, hot, dirty = 0, 0, {}, true
local menu, scroll, dragging, thumb, last_ask = nil, 0, nil, nil, -1
local skipped_card, sub_base = nil, nil
local note = nil -- the note about a scene in the credits, while they run
local p = { pos = 0, dur = 0, pause = false, vol = 100, mute = false, speed = 1, idx = 0, fs = false, chapters = {}, tracks = {}, cache = 0 }
local data = { queue = {}, upnext = 10, autoplay = true }

local function hms(t)
  t = math.max(0, math.floor(t or 0))
  local h, m, s = math.floor(t / 3600), math.floor(t / 60) % 60, t % 60
  return h > 0 and string.format('%d:%02d:%02d', h, m, s) or string.format('%d:%02d', m, s)
end
local function esc(s) return (tostring(s or ''):gsub('\\', '\\\226\129\160'):gsub('{', '\\{'):gsub('\n', ' ')) end
local function clip(s, n)
  s = tostring(s or '')
  local out, c = {}, 0
  for ch in s:gmatch('[%z\1-\127\194-\244][\128-\191]*') do c = c + 1; if c > n then return table.concat(out) .. '…' end; out[c] = ch end
  return s
end

-- drawing ---------------------------------------------------------------
local ass
local function alpha(a) return string.format('%02X', math.floor(255 - 255 * a * visible + .5)) end
local function box(x1, y1, x2, y2, col, a, r, blur)
  if x2 <= x1 then return end
  ass:new_event()
  ass:append(string.format('{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H%s&\\1a&H%s&%s}', col, alpha(a), blur and ('\\blur' .. blur) or ''))
  ass:draw_start()
  if r and r > 0 then ass:round_rect_cw(x1, y1, x2, y2, math.min(r, (x2 - x1) / 2)) else ass:rect_cw(x1, y1, x2, y2) end
  ass:draw_stop()
end
local function text(x, y, an, size, s, col, a, font, bold)
  ass:new_event()
  ass:append(string.format('{\\an%d\\pos(%.1f,%.1f)\\fs%d\\fn%s\\b%d\\bord0\\shad0\\blur0\\q2\\1c&H%s&\\1a&H%s&}%s', an, x, y, size, font or TEXT, bold and 1 or 0, col or INK, alpha(a or 1), esc(s)))
end
local function shape(x, y, d, col, a, k)
  ass:new_event()
  ass:append(string.format('{\\an7\\pos(%.1f,%.1f)\\fscx%d\\fscy%d\\bord0\\shad0\\1c&H%s&\\1a&H%s&\\p1}%s{\\p0}', x, y, 100 * (k or 1), 100 * (k or 1), col or INK, alpha(a or 1), d))
end
-- 24x24 icons
local I = {
  play = 'm 7 4 l 20 12 l 7 20', pause = 'm 6 4 l 10 4 l 10 20 l 6 20 m 14 4 l 18 4 l 18 20 l 14 20',
  next = 'm 5 5 l 15 12 l 5 19 m 16 5 l 19 5 l 19 19 l 16 19', prev = 'm 19 5 l 9 12 l 19 19 m 5 5 l 8 5 l 8 19 l 5 19',
  back = 'm 14 4 l 16 6 l 10 12 l 16 18 l 14 20 l 6 12', vol = 'm 3 9 l 7 9 l 12 4 l 12 20 l 7 15 l 3 15 m 15 9 l 17 9 l 17 15 l 15 15 m 19 6 l 21 6 l 21 18 l 19 18',
  mute = 'm 3 9 l 7 9 l 12 4 l 12 20 l 7 15 l 3 15', list = 'm 4 5 l 20 5 l 20 7 l 4 7 m 4 11 l 20 11 l 20 13 l 4 13 m 4 17 l 14 17 l 14 19 l 4 19',
  min = 'm 4 11 l 20 11 l 20 13 l 4 13', close = 'm 5 4 l 12 11 l 19 4 l 20 5 l 13 12 l 20 19 l 19 20 l 12 13 l 5 20 l 4 19 l 11 12 l 4 5',
  full = 'm 4 4 l 10 4 l 10 6 l 6 6 l 6 10 l 4 10 m 14 4 l 20 4 l 20 10 l 18 10 l 18 6 l 14 6 m 4 14 l 6 14 l 6 18 l 10 18 l 10 20 l 4 20 m 18 14 l 20 14 l 20 20 l 14 20 l 14 18 l 18 18',
}
local function over(b) return inside and mx >= b[1] and mx <= b[3] and my >= b[2] and my <= b[4] end
local function add(b, act, extra) b.act = act; b.extra = extra; hot[#hot + 1] = b; return over(b) end
local function icon(name, cx, cy, act, k)
  k = k or 1
  local o = add({ cx - 19, cy - 19, cx + 19, cy + 19 }, act)
  if o then box(cx - 19, cy - 19, cx + 19, cy + 19, INK, .14, 19) end
  shape(cx - 12 * k, cy - 12 * k, I[name], o and accent or INK, 1, k)
end
local function chip(xr, cy, label, act, on)
  local w = 18 + #label * 8
  local b = { xr - w, cy - 15, xr, cy + 15 }
  local o = add(b, act)
  if o or on then box(b[1], b[2], b[3], b[4], INK, .14, 8) end
  text((b[1] + b[3]) / 2, cy, 5, 17, label, (o or on) and accent or INK)
  return xr - w - 4
end

-- queue / chapters ------------------------------------------------------
local function item(i) return data.queue[(i or p.idx) + 1] end
local function current_chapter()
  local c, e
  for i, ch in ipairs(p.chapters) do if ch.time <= p.pos + .05 then c, e = ch, p.chapters[i + 1] end end
  return c, e and e.time or p.dur
end
local function chapter_kind(c)
  local t = ((c and c.title) or ''):lower()
  if t:find('intro') or t:find('opening') or t == 'op' or t:find('recap') then return 'intro' end
  if t:find('credit') or t:find('ending') or t == 'ed' or t:find('outro') then return 'credits' end
end
-- A film with a scene in the credits: where they begin, and where the scene is if the file has a chapter for it.
local function credits()
  for i = #p.chapters, 1, -1 do
    local c, after = p.chapters[i], p.chapters[i + 1]
    if chapter_kind(c) == 'credits' and c.time > p.dur * .4 then return c.time, after and after.time end
  end
  return p.dur - math.max(60, math.min(360, p.dur * .045))
end
local NOTE = { during = "There's a scene during the credits", after = "There's a scene after the credits", both = 'There are scenes during and after the credits' }
-- Opens the note when the credits begin, folds it into its light after a while, and lets it go once the scene has come.
local function mind_note()
  local q = item(); local what = q and NOTE[q.sting or '']
  local from, scene; if what and p.dur > 60 then from, scene = credits() end
  if not from or p.pos < from or p.pos > p.dur - 3 or (scene and p.pos >= scene - .5) then if note then note = nil; dirty = true end; return end
  if not note then note = { k = data.motion and 0 or 1, since = mp.get_time() }; dirty = true end
  note.what, note.scene = what, scene
  local want = (visible > 0 or mp.get_time() - note.since < 10) and 1 or 0
  if note.k ~= want then
    note.k = not data.motion and want or want > note.k and math.min(1, note.k + .09) or math.max(0, note.k - .07); dirty = true
  end
end
local function do_skip()
  if note and note.scene then mp.commandv('seek', note.scene, 'absolute+exact'); return end
  local c, e = current_chapter()
  if chapter_kind(c) == 'intro' then mp.commandv('seek', e, 'absolute+exact') elseif chapter_kind(c) == 'credits' and item(p.idx + 1) then mp.commandv('playlist-next') end
end

-- menus -----------------------------------------------------------------
local LANG = { eng = 'English', en = 'English', jpn = 'Japanese', ja = 'Japanese', hin = 'Hindi', hi = 'Hindi', chi = 'Chinese', zho = 'Chinese', zh = 'Chinese', kor = 'Korean', spa = 'Spanish', fre = 'French', fra = 'French', ger = 'German', deu = 'German', por = 'Portuguese', ita = 'Italian', rus = 'Russian', ara = 'Arabic', tam = 'Tamil', tel = 'Telugu' }
local function rows()
  local r = {}
  if menu == 'audio' or menu == 'sub' then
    if menu == 'sub' then r[1] = { 'Off', '', not mp.get_property_number('sid'), function() mp.set_property('sid', 'no'); mp.commandv('script-message', 'vitrine-lang', 'sub', 'no') end } end
    for _, t in ipairs(p.tracks) do if t.type == menu then
      local d = {}
      if t.title and t.title ~= '' then d[#d + 1] = t.title end
      if t['demux-channel-count'] then d[#d + 1] = ({ [1] = 'Mono', [2] = 'Stereo', [6] = '5.1', [8] = '7.1' })[t['demux-channel-count']] or (t['demux-channel-count'] .. ' ch') end
      if t.codec then d[#d + 1] = t.codec:upper():gsub('HDMV_PGS_SUBTITLE', 'PGS'):gsub('SUBRIP', 'SRT') end
      r[#r + 1] = { LANG[t.lang or ''] or t.lang or ('Track ' .. t.id), table.concat(d, ' · '), t.selected, function()
        mp.set_property(menu == 'audio' and 'aid' or 'sid', t.id)
        if t.lang then mp.commandv('script-message', 'vitrine-lang', menu, t.lang) end
      end }
    end end
  elseif menu == 'speed' then
    for _, v in ipairs { .5, .75, 1, 1.25, 1.5, 1.75, 2, 2.5 } do r[#r + 1] = { v .. '×', v == 1 and 'Normal' or '', math.abs(p.speed - v) < .01, function() mp.set_property_number('speed', v) end } end
  elseif menu == 'chapters' then
    local cur = current_chapter()
    for i, c in ipairs(p.chapters) do r[#r + 1] = { (c.title and c.title ~= '') and c.title or ('Chapter ' .. i), hms(c.time), c == cur, function() mp.commandv('seek', c.time, 'absolute+exact') end } end
  elseif menu == 'episodes' then
    for i, q in ipairs(data.queue) do r[#r + 1] = { q.label, q.title, i - 1 == p.idx, function() mp.set_property_number('playlist-pos', i - 1) end, q.watched } end
  end
  return r
end
local TITLES = { audio = 'Audio', sub = 'Subtitles', speed = 'Speed', chapters = 'Chapters', episodes = 'Up next' }
local function menu_page() return math.max(3, math.floor((H - 210) / 44)) end
local function open(m)
  if menu == m then menu = nil else
    menu = m; scroll = 0
    for i, r in ipairs(rows()) do if r[3] then scroll = math.max(0, i - math.ceil(menu_page() / 2)) end end
  end
  last_move = mp.get_time(); dirty = true
end
local function draw_menu()
  local r, page = rows(), menu_page()
  scroll = math.max(0, math.min(scroll, #r - page))
  local n = math.min(page, math.max(#r, 1))
  local w = menu == 'episodes' and 400 or 320
  local x2, y2 = W - 28, H - 118
  local x1, y1 = x2 - w, y2 - n * 44 - 52
  add({ x1, y1, x2, y2 }, function() end)
  box(x1, y1, x2, y2, WALL, .93, 14)
  text(x1 + 20, y1 + 28, 4, 24, TITLES[menu], INK, 1, DISPLAY)
  if #r == 0 then text(x1 + 20, y1 + 68, 4, 17, menu == 'sub' and 'No subtitles in this file' or 'Nothing here', DIM) end
  for k = 1, math.min(n, #r) do
    local e = r[k + scroll]; local y = y1 + 46 + (k - 1) * 44
    local o = add({ x1 + 8, y, x2 - 8, y + 42 }, function() e[4](); menu = nil end)
    if o then box(x1 + 8, y, x2 - 8, y + 42, INK, .1, 8) end
    if e[3] then box(x1 + 8, y + 9, x1 + 11, y + 33, accent, 1, 1) end
    local label_w = menu == 'episodes' and 82 or 0
    text(x1 + 22, y + 21, 4, 18, clip(e[1], 26), e[3] and accent or (e[5] and DIM or INK))
    if label_w > 0 then text(x1 + 22 + label_w, y + 21, 4, 17, clip(e[2], 31), e[5] and DIM or INK, .9)
    else text(x2 - 22, y + 21, 6, 15, clip(e[2], 24), DIM) end
  end
  if #r > page then
    local h = n * 44; local b = h * page / #r; local t = y1 + 46 + (h - b) * scroll / (#r - page)
    box(x2 - 5, t, x2 - 2, t + b, DIM, .7, 1)
  end
end

-- main draw -------------------------------------------------------------
local bar = {}
-- Kept apart from `thumb`: a late picture replaces that table while the old one is still on screen.
local thumb_on = false
local function hide_thumb() if thumb_on then mp.commandv('overlay-remove', 40); thumb_on = false end end
local function bar_time(x) return math.max(0, math.min(1, (x - bar[1]) / (bar[3] - bar[1]))) * p.dur end

-- A card that says what's coming. It folds up into one small light, which stays on until the scene.
local function draw_note(lift)
  local k = note.k * note.k * (3 - 2 * note.k)
  local wide, h = note.what == NOTE.both and 424 or 344, note.scene and 66 or 48
  local x2 = W - 28; local x1 = x2 - 24 - (wide - 24) * k; local mid = H - lift - 24 - (h / 2 - 24) * k
  local top, bottom = mid - 12 - (h / 2 - 12) * k, mid + 12 + (h / 2 - 12) * k
  local o = note.scene and k > .5 and add({ x1, top, x2, bottom }, do_skip)
  box(x1, top, x2, bottom, WALL, .88 * k, 14)
  local lx = x1 + 12 + 14 * k
  box(lx - 9, mid - 9, lx + 9, mid + 9, accent, .3 + .25 * k, 9, 7)
  box(lx - 3.5, mid - 3.5, lx + 3.5, mid + 3.5, accent, .7 + .3 * k, 3.5)
  local a = math.max(0, k * 3 - 2); if a <= 0 then return end
  text(x1 + 46, note.scene and mid - 10 or mid, 4, 19, note.what, INK, a)
  if note.scene then text(x1 + 46, mid + 13, 4, 15, 'Go to it', o and accent or DIM, a) end
end
local function draw()
  dirty = false
  hot = {}
  ass = assdraw.ass_new()
  local real = visible
  local q, nxt = item(), item(p.idx + 1)

  -- prompts are visible even when the controls are hidden
  visible = 1
  local ch, ch_end = current_chapter(); local kind = chapter_kind(ch)
  local lift = real > 0 and 128 or 40
  local left = p.dur - p.pos
  local carded = false
  if kind == 'intro' and p.dur > 0 and not menu then
    local b = { W - 188, H - lift - 44, W - 28, H - lift }
    local o = add(b, do_skip); box(b[1], b[2], b[3], b[4], o and accent or WALL, o and 1 or .85, 22)
    text((b[1] + b[3]) / 2, (b[2] + b[4]) / 2, 5, 19, 'Skip ' .. ((ch.title or ''):lower():find('recap') and 'recap' or 'intro'), o and WALL or INK)
  elseif nxt and data.autoplay and not menu and p.dur > 60 and (left <= data.upnext or kind == 'credits') and left > 0 and skipped_card ~= p.idx then
    carded = true
    local b = { W - 388, H - lift - 84, W - 28, H - lift }
    local o = add(b, function() mp.commandv('playlist-next') end)
    box(b[1], b[2], b[3], b[4], WALL, .92, 14)
    box(b[1], b[4] - 3, b[1] + (b[3] - b[1]) * math.max(0, 1 - left / math.max(data.upnext, 1)), b[4], accent, 1)
    text(b[1] + 20, b[2] + 24, 4, 15, 'Next: ' .. nxt.label .. ((nxt.gap or '') ~= '' and '  ·  ' .. nxt.gap or ''), DIM)
    text(b[1] + 20, b[2] + 52, 4, 21, clip(nxt.title ~= '' and nxt.title or nxt.label, 30), o and accent or INK, 1, DISPLAY)
    if add({ b[3] - 34, b[2] + 4, b[3] - 6, b[2] + 32 }, function() skipped_card = p.idx end) then box(b[3] - 34, b[2] + 4, b[3] - 6, b[2] + 32, INK, .14, 14) end
    text(b[3] - 20, b[2] + 17, 5, 20, '×', INK)
  end
  if note and not menu then draw_note(lift + (carded and 96 or 0)) end
  visible = real
  if visible <= 0 then hide_thumb(); ov.res_x, ov.res_y, ov.data = W, H, ass.text; ov:update(); return end

  box(-80, H - 120, W + 80, H + 80, '000000', .78, 0, 40)
  box(-80, -80, W + 80, 60, '000000', .6, 0, 40)
  -- top: back, title
  icon('back', 44, 44, function() mp.commandv('script-message', 'vitrine-close') end)
  if q then
    text(76, q.title ~= '' and 34 or 44, 4, 27, clip(q.show or q.label, 60), INK, 1, DISPLAY)
    if q.title ~= '' then text(77, 60, 4, 16, q.label .. '  ' .. clip(q.title, 70), DIM) end
  end
  local clock = 'Ends at ' .. os.date('%H:%M', os.time() + math.floor(math.max(0, left) / math.max(p.speed, .1)))
  icon('min', W - 88, 44, function() mp.commandv('script-message', 'vitrine-window', 'min') end, .7)
  icon('close', W - 44, 44, function() mp.commandv('script-message', 'vitrine-window', 'close') end, .7)
  if p.dur > 0 then text(W - 122, 44, 6, 16, clock, DIM) end

  -- seek bar, cut at chapters
  local x1, x2, y = 28, W - 28, H - 92
  bar = { x1, y - 12, x2, y + 12 }
  local on = add({ x1, y - 12, x2, y + 12 }, 'seek') or dragging == 'seek'
  local h = on and 4 or 2.5
  local frac = p.dur > 0 and p.pos / p.dur or 0
  local cuts = { 0 }
  for _, c in ipairs(p.chapters) do if p.dur > 0 and c.time > 1 then cuts[#cuts + 1] = c.time / p.dur end end
  cuts[#cuts + 1] = 1
  for i = 1, #cuts - 1 do
    local a, b = x1 + (x2 - x1) * cuts[i] + (i > 1 and 1.5 or 0), x1 + (x2 - x1) * cuts[i + 1] - (i < #cuts - 1 and 1.5 or 0)
    box(a, y - h, b, y + h, INK, .25, 1)
    local buf = x1 + (x2 - x1) * math.min(1, p.dur > 0 and p.cache / p.dur or 0)
    box(a, y - h, math.min(b, buf), y + h, INK, .2, 1)
    box(a, y - h, math.min(b, x1 + (x2 - x1) * frac), y + h, accent, 1, 1)
  end
  box(x1 + (x2 - x1) * frac - 7, y - 7, x1 + (x2 - x1) * frac + 7, y + 7, INK, on and 1 or 0, 7)
  if on and p.dur > 0 and inside and not menu then
    local t = bar_time(mx); local tx = math.max(150, math.min(W - 150, mx))
    if math.abs(t - last_ask) > p.dur / 400 then last_ask = t; mp.commandv('script-message', 'vitrine-thumb', string.format('%.2f', t)) end
    local name
    for _, c in ipairs(p.chapters) do if c.time <= t then name = c.title end end
    if thumb and thumb.w then
      local tw, th = thumb.w / S, thumb.h / S
      box(tx - tw / 2 - 3, y - 48 - th - 3, tx + tw / 2 + 3, y - 48 + 3, INK, .9, 3)
      mp.commandv('overlay-add', 40, math.floor((tx - tw / 2) * S), math.floor((y - 48 - th) * S), thumb.file, 0, 'bgra', thumb.w, thumb.h, thumb.w * 4)
      thumb_on = true
    end
    text(tx, y - 28, 5, 17, hms(t) .. ((name and name ~= '') and ('   ' .. clip(name, 34)) or ''), INK)
  else hide_thumb() end

  -- season ribbon: the queue near the current episode, sized by runtime
  if #data.queue > 1 and q then
    local from, to = p.idx, p.idx
    while data.queue[from] and data.queue[from].season == q.season do from = from - 1 end
    while data.queue[to + 2] and data.queue[to + 2].season == q.season do to = to + 1 end
    local total = 0
    for i = from, to do total = total + math.max(60, data.queue[i + 1].dur or 60) end
    local x, ry = x1, H - 16
    for i = from, to do
      local e = data.queue[i + 1]; local w = (x2 - x1) * math.max(60, e.dur or 60) / total
      local o = add({ x, ry - 8, x + w, ry + 9 }, function() mp.set_property_number('playlist-pos', i) end)
      box(x + 1, ry - (o and 4 or 2), x + w - 1, ry + (o and 4 or 2), i == p.idx and accent or INK, i == p.idx and 1 or (e.watched and .55 or .2), 1)
      if o then
        local s = e.label .. '  ' .. clip(e.title, 40); local tw = #s * 7.6 + 24; local cx = math.max(tw / 2 + 28, math.min(W - tw / 2 - 28, x + w / 2))
        box(cx - tw / 2, ry - 42, cx + tw / 2, ry - 12, WALL, .97, 8); text(cx, ry - 27, 5, 16, s, INK)
      end
      x = x + w
    end
  end

  -- controls
  local cy = H - 52
  icon('prev', 48, cy, function() mp.commandv('playlist-prev') end, .8)
  icon(p.pause and 'play' or 'pause', 92, cy, function() mp.commandv('cycle', 'pause') end, 1.15)
  icon('next', 136, cy, function() mp.commandv('playlist-next') end, .8)
  icon((p.mute or p.vol == 0) and 'mute' or 'vol', 186, cy, function() mp.commandv('cycle', 'mute') end, .85)
  local vx1, vx2 = 210, 300
  add({ vx1 - 6, cy - 12, vx2 + 6, cy + 12 }, 'volume'); bar.v1, bar.v2 = vx1, vx2
  box(vx1, cy - 1.5, vx2, cy + 1.5, INK, .25, 1); box(vx1, cy - 1.5, vx1 + (vx2 - vx1) * math.min(1, p.vol / 100), cy + 1.5, p.vol > 100 and accent or INK, p.mute and .3 or 1, 1)
  text(318, cy, 4, 18, hms(p.pos) .. '  /  ' .. hms(p.dur), INK)
  icon('full', W - 48, cy, function() mp.commandv('cycle', 'fullscreen') end, .85)
  local x = W - 78
  if #data.queue > 1 then x = chip(x, cy, 'Episodes', function() open('episodes') end, menu == 'episodes') end
  if #p.chapters > 1 then x = chip(x, cy, 'Chapters', function() open('chapters') end, menu == 'chapters') end
  x = chip(x, cy, 'Subtitles', function() open('sub') end, menu == 'sub')
  x = chip(x, cy, 'Audio', function() open('audio') end, menu == 'audio')
  chip(x, cy, (p.speed == 1 and '1' or string.format('%g', p.speed)) .. 'x', function() open('speed') end, menu == 'speed')
  if menu then draw_menu() end
  ov.res_x, ov.res_y, ov.data = W, H, ass.text
  ov:update()
end

-- loop ------------------------------------------------------------------
local function busy()
  if menu or dragging or p.pause then return true end
  for i = 1, #hot do if hot[i].act ~= nil and visible > 0 and over(hot[i]) then return true end end
end
mp.add_periodic_timer(1 / 30, function()
  local want = (mp.get_time() - last_move < 2.2 or busy()) and 1 or 0
  if not inside and not p.pause and not menu then want = mp.get_time() - last_move < .6 and 1 or 0 end
  if want ~= visible then
    visible = want == 1 and math.min(1, visible + .25) or math.max(0, visible - .12); dirty = true
    -- lift plain subtitles above the controls while they are showing
    if visible > 0 and not sub_base then
      sub_base = mp.get_property_number('sub-pos', 100); mp.set_property_number('sub-pos', math.min(sub_base, 82))
    elseif visible == 0 and sub_base then mp.set_property_number('sub-pos', sub_base); sub_base = nil end
  end
  mind_note()
  if dirty then draw() end
end)

local function resize()
  local d = mp.get_property_native('osd-dimensions')
  if not d or d.w == 0 then return end
  S = math.max(.75, math.min(3, math.min(d.h / 720, d.w / 1080)))
  W, H = d.w / S, d.h / S; dirty = true
end
mp.observe_property('osd-dimensions', 'native', resize)
mp.observe_property('mouse-pos', 'native', function(_, m)
  if not m then return end
  local x, y = m.x / S, m.y / S
  if x == mx and y == my and m.hover == inside then return end
  mx, my, inside = x, y, m.hover; last_move = mp.get_time(); dirty = true
  if dragging == 'seek' and p.dur > 0 then mp.commandv('seek', bar_time(mx), 'absolute+keyframes') end
  if dragging == 'volume' then mp.set_property_number('volume', math.max(0, math.min(100, (mx - bar.v1) / (bar.v2 - bar.v1) * 100))) end
end)
local function obs(name, kind, f) mp.observe_property(name, kind, function(_, v) f(v); if visible > 0 or name == 'time-pos' then dirty = true end end) end
local last_draw = 0
mp.observe_property('time-pos', 'number', function(_, v)
  p.pos = v or 0
  if mp.get_time() - last_draw > .2 then last_draw = mp.get_time(); dirty = true end
end)
obs('duration', 'number', function(v) p.dur = v or 0 end)
obs('pause', 'bool', function(v) p.pause = v; last_move = mp.get_time() end)
obs('volume', 'number', function(v) p.vol = v or 0; last_move = mp.get_time() end)
obs('mute', 'bool', function(v) p.mute = v end)
obs('speed', 'number', function(v) p.speed = v or 1 end)
obs('playlist-pos', 'number', function(v) p.idx = v or 0; menu = nil; last_ask = -1; hide_thumb(); thumb = nil; last_move = mp.get_time() end)
obs('chapter-list', 'native', function(v) p.chapters = v or {} end)
obs('track-list', 'native', function(v) p.tracks = v or {} end)
obs('demuxer-cache-time', 'number', function(v) p.cache = v or 0 end)
mp.observe_property('user-data/vitrine', 'native', function(_, v)
  if type(v) ~= 'table' or not v.queue then return end
  data = v; accent = v.accent or GLASS; dirty = true
end)
mp.register_script_message('vitrine-thumb-ready', function(w, h, file) thumb = { w = tonumber(w), h = tonumber(h), file = file }; dirty = true end)

local click
function click(e)
  if e.event == 'press' then click({ event = 'down' }); click({ event = 'up' }); return end
  if e.event == 'down' then
    last_move = mp.get_time()
    for i = #hot, 1, -1 do
      if over(hot[i]) then
        local a = hot[i].act
        if a == 'seek' then dragging = 'seek'; mp.commandv('seek', bar_time(mx), 'absolute+exact')
        elseif a == 'volume' then dragging = 'volume'; mp.set_property_number('volume', math.max(0, math.min(100, (mx - bar.v1) / (bar.v2 - bar.v1) * 100)))
        else dragging = 'ui'; a() end
        dirty = true; return
      end
    end
    if menu then menu = nil; dragging = 'ui'; dirty = true; return end
    if my < 60 and not mp.get_property_bool('fullscreen') then dragging = 'ui'; mp.commandv('script-message', 'vitrine-window', 'drag'); return end
    dragging = nil; mp.commandv('cycle', 'pause')
  elseif e.event == 'up' then
    if dragging == 'seek' and p.dur > 0 then mp.commandv('seek', bar_time(mx), 'absolute+exact') end
    dragging = nil; dirty = true
  end
end
mp.add_forced_key_binding('MBTN_LEFT', 'click', click, { complex = true })
mp.add_forced_key_binding('MBTN_LEFT_DBL', 'dbl', function()
  for i = 1, #hot do if over(hot[i]) then return end end
  mp.commandv('cycle', 'fullscreen')
end)
local function wheel(d, name)
  mp.add_forced_key_binding(name, name, function() if menu then scroll = scroll - d; dirty = true else mp.commandv('add', 'volume', d * 5) end end)
end
wheel(1, 'WHEEL_UP'); wheel(-1, 'WHEEL_DOWN')
mp.add_forced_key_binding('ESC', 'escape', function()
  if menu then menu = nil; dirty = true elseif mp.get_property_bool('fullscreen') and not data.full then mp.set_property_bool('fullscreen', false) else mp.commandv('script-message', 'vitrine-close') end
end)
mp.add_key_binding(nil, 'audio', function() open('audio') end)
mp.add_key_binding(nil, 'subs', function() open('sub') end)
mp.add_key_binding(nil, 'episodes', function() open('episodes') end)
mp.add_key_binding(nil, 'skip', do_skip)
mp.register_event('file-loaded', function() skipped_card = nil; note = nil; last_move = mp.get_time(); dirty = true end)
