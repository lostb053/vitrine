-- Vitrine's player overlay. Talks to the app with script messages; the app publishes user-data/vitrine.
local mp = require 'mp'
local assdraw = require 'mp.assdraw'

local INK, DIM, WALL, GLASS = 'E8ECE6', '9AA08D', '13140D', 'BFD68F' -- BGR
local accent = GLASS
local DISPLAY, TEXT = 'Bahnschrift', 'Bahnschrift'

-- Newer mpv lets go of the mouse button as soon as the mouse moves, to drag its own window. That would end every drag in here.
-- While Vitrine's window is dragged it is wanted: Windows keeps the real release to itself.
local function mpv_lets_go(on) mp.set_property('input-builtin-dragging', on and 'yes' or 'no') end
mpv_lets_go(false)
local ov = mp.create_osd_overlay('ass-events')
local W, H, S = 1280, 720, 1
local mx, my, inside = -1, -1, false
local visible, last_move, hot, dirty = 0, 0, {}, true
local menu, scroll, dragging, thumb, last_ask = nil, 0, nil, nil, -1
local panel = nil -- 'info' or 'keys': unlike a menu, these don't hold the controls on screen
local skipped_card, sub_base = nil, nil
local scene, saving, fly = nil, nil, nil -- the scene being marked, what became of the last one, and its way from the seek bar to the shelf
local shelf = {} -- the scenes saved while this player is open
local note = nil -- the note about a scene in the credits, while they run
local p = { pos = 0, dur = 0, pause = false, vol = 100, vol_max = 200, mute = false, speed = 1, idx = 0, fs = false, chapters = {}, tracks = {}, cache = 0 }
local data = { queue = {}, upnext = 10, autoplay = true }
local mini = false -- Vitrine shows the video small and paused below its shelf
local held = nil -- the row of the queue that is being dragged
local put_back = -1 -- when another key ended such a drag: newer mpv reports that before the key itself

local bar = {}
-- The volume at a point of its bar. It holds on to 100% a little, because that is what people aim for.
local function bar_volume(x)
  local v = math.max(0, math.min(1, (x - bar.v1) / (bar.v2 - bar.v1))) * math.max(100, p.vol_max)
  return p.vol_max > 100 and math.abs(v - 100) < p.vol_max * .025 and 100 or math.floor(v + .5)
end
local function bar_time(x) return math.max(0, math.min(1, (x - bar[1]) / (bar[3] - bar[1]))) * p.dur end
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
  more = 'm 10 3 l 14 3 l 14 7 l 10 7 m 10 10 l 14 10 l 14 14 l 10 14 m 10 17 l 14 17 l 14 21 l 10 21', left = 'm 14 5 l 16 7 l 11 12 l 16 17 l 14 19 l 7 12',
  min = 'm 4 11 l 20 11 l 20 13 l 4 13', close = 'm 5 4 l 12 11 l 19 4 l 20 5 l 13 12 l 20 19 l 19 20 l 12 13 l 5 20 l 4 19 l 11 12 l 4 5',
  full = 'm 4 4 l 10 4 l 10 6 l 6 6 l 6 10 l 4 10 m 14 4 l 20 4 l 20 10 l 18 10 l 18 6 l 14 6 m 4 14 l 6 14 l 6 18 l 10 18 l 10 20 l 4 20 m 18 14 l 20 14 l 20 20 l 14 20 l 14 18 l 18 18',
}
local function over(b) return inside and mx >= b[1] and mx <= b[3] and my >= b[2] and my <= b[4] end
local function add(b, act, extra) b.act = act; b.extra = extra; hot[#hot + 1] = b; return over(b) end
local function icon(name, cx, cy, act, k, extra)
  k = k or 1
  local o = add({ cx - 19, cy - 19, cx + 19, cy + 19 }, act, extra)
  if o then box(cx - 19, cy - 19, cx + 19, cy + 19, INK, .14, 19) end
  shape(cx - 12 * k, cy - 12 * k, I[name], o and accent or INK, 1, k)
end
local function chip(xr, cy, label, act, on, extra)
  local w = 18 + #label * 8
  local b = { xr - w, cy - 15, xr, cy + 15 }
  local o = add(b, act, extra)
  if o or on then box(b[1], b[2], b[3], b[4], INK, .14, 8) end
  text((b[1] + b[3]) / 2, cy, 5, label == '×' and 26 or 17, label, (o or on) and accent or INK)
  return xr - w - 4
end

-- queue / chapters ------------------------------------------------------
local function item(i) return data.queue[(i or p.idx) + 1] end
local title, base -- whose languages are set, and the ones from the settings
local function take(v)
  if type(v) ~= 'table' or not v.queue then return end
  data = v; dirty = true
end
-- A shelf has many titles, each with its own languages. A track picked for one means nothing to the next.
mp.add_hook('on_load', 50, function()
  if #data.queue == 0 then take(mp.get_property_native('user-data/vitrine')) end
  local q = item(mp.get_property_number('playlist-pos', 0))
  if not data.shelf or not q or q.entry == title then return end
  base = base or { alang = mp.get_property('alang'), slang = mp.get_property('slang'), sid = mp.get_property('options/sid') }
  title = q.entry
  mp.set_property('aid', 'auto'); mp.set_property('alang', q.alang ~= '' and q.alang or base.alang)
  mp.set_property('sid', q.slang == 'no' and 'no' or q.slang ~= '' and 'auto' or base.sid)
  mp.set_property('slang', q.slang ~= '' and q.slang ~= 'no' and q.slang or base.slang)
end)
-- Keeps a choice of language for the title it was made for.
local function remember(kind, lang)
  local now = item()
  for _, q in ipairs(data.queue) do if now and q.entry == now.entry then q[kind == 'audio' and 'alang' or 'slang'] = lang end end
  mp.commandv('script-message', 'vitrine-lang', kind, lang)
end
local function current_chapter()
  local c, e
  for i, ch in ipairs(p.chapters) do if ch.time <= p.pos + .05 then c, e = ch, p.chapters[i + 1] end end
  return c, e and e.time or p.dur
end
-- What a chapter's name says it is. Only whole words count, so "Introducing Mara" is no intro, and only where such a chapter belongs:
-- an intro is short and comes early, and the credits come late.
local function chapter_kind(c, till)
  local w, n = {}, 0
  for x in ((c and c.title) or ''):lower():gmatch('%w+') do n = n + 1; w[x] = true; if x:find('^op%d+$') then w.op = true elseif x:find('^ed%d+$') then w.ed = true end end
  if n == 0 or p.dur <= 0 then return end
  if (w.intro or w.recap or (w.opening and n <= 2) or (w.op and n <= 2)) and c.time < p.dur * .5 and (till or p.dur) - c.time < 420 then return 'intro' end
  if (w.credits or w.credit or w.outro or (w.ending and n <= 2) or (w.ed and n <= 2)) and c.time > p.dur * .5 then return 'credits' end
end
-- A film with a scene in the credits: where they begin, and where the scene is if the file has a chapter for it.
local function credits()
  for i = #p.chapters, 1, -1 do
    local c, after = p.chapters[i], p.chapters[i + 1]
    if chapter_kind(c) == 'credits' then return c.time, after and after.time end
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
  if chapter_kind(c, e) == 'intro' then mp.commandv('seek', e, 'absolute+exact') elseif chapter_kind(c) == 'credits' and item(p.idx + 1) then mp.commandv('playlist-next') end
end

-- saving a scene -------------------------------------------------------
local function ease(k) return k * k * (3 - 2 * k) end
local function scene_off()
  scene = nil; dirty = true
  mp.remove_key_binding('scene-save')
end
local function scene_save()
  if not scene or not scene.b then return end
  local a, b = scene.a, scene.b
  if data.motion and visible > 0 and p.dur > 0 then fly = { k = 0, a = a / p.dur, b = b / p.dur } end
  saving = { state = 'saving', part = 0, more = saving and saving.state == 'saving' and saving.more + 1 or 0 }
  mp.commandv('script-message', 'vitrine-scene', string.format('%.3f', a), string.format('%.3f', b))
  scene_off()
end
local function scene_end()
  local a, b = math.min(scene.a, p.pos), math.max(scene.a, p.pos)
  if b - a < .5 then return end
  scene.a, scene.b = a, b; mp.set_property_bool('pause', true); dirty = true
end
-- One key moves it along: where it starts, where it ends, save.
local function scene_key()
  if p.dur <= 0 then return end
  if not scene then scene = { a = p.pos, sa = p.pos, sb = p.pos, k = data.motion and 0 or 1 }; menu = nil; dirty = true
    -- Enter would go to the next episode otherwise
    mp.add_forced_key_binding('ENTER', 'scene-save', function() if scene and scene.b then scene_save() else scene_end() end end)
  elseif not scene.b then scene_end() else scene_save() end
end
local function scene_play()
  if not scene then return end
  mp.commandv('seek', scene.a, 'absolute+exact'); scene.playing = true; mp.set_property_bool('pause', false)
end
local function scene_drag(final)
  local t = bar_time(mx); scene.playing = nil
  if dragging == 'from' then scene.a = math.max(0, math.min(t, scene.b - .5)); t = scene.a
  else scene.b = math.min(p.dur, math.max(t, scene.a + .5)); t = scene.b end
  mp.commandv('seek', t, final and 'absolute+exact' or 'absolute+keyframes'); dirty = true
end
local function toward(now, want) if not data.motion or math.abs(want - now) < p.dur / 4000 then return want end; return now + (want - now) * .35 end
local function mind_scene()
  if scene then
    if not scene.b and p.pos > p.dur - .4 then scene_end() end
    if scene.playing and p.pos >= scene.b then scene.playing = nil; mp.set_property_bool('pause', true) end
    local a, b = toward(scene.sa, scene.a), scene.b and toward(scene.sb, scene.b) or p.pos
    if a ~= scene.sa or b ~= scene.sb then scene.sa, scene.sb = a, b; dirty = true end
    if scene.k < 1 then scene.k = math.min(1, scene.k + .14); dirty = true end
  end
  if fly then fly.k = fly.k + .07; if fly.k >= 1 then fly = nil end; dirty = true end
  local new = shelf[#shelf]
  if new and new < 1 then shelf[#shelf] = data.motion and math.min(1, new + .06) or 1; dirty = true end
  if saving and saving.state ~= 'saving' and mp.get_time() - saving.since > (saving.state == 'failed' and 12 or 7) then saving = nil; dirty = true end
end
mp.register_script_message('vitrine-scene-state', function(kind, what, extra)
  if kind == 'part' then if saving and saving.state == 'saving' then saving.part = tonumber(what) or 0; dirty = true end; return end
  if kind == 'saved' then if #shelf == 9 then table.remove(shelf, 1) end; shelf[#shelf + 1] = 0 end
  local more = saving and saving.more or 0
  if more > 0 and kind ~= 'failed' then saving = { state = 'saving', part = 0, more = more - 1 } else saving = { state = kind, text = what, extra = extra, since = mp.get_time(), more = 0 } end
  dirty = true
end)

-- menus -----------------------------------------------------------------
local LANG = { eng = 'English', en = 'English', jpn = 'Japanese', ja = 'Japanese', hin = 'Hindi', hi = 'Hindi', chi = 'Chinese', zho = 'Chinese', zh = 'Chinese', kor = 'Korean', spa = 'Spanish', fre = 'French', fra = 'French', ger = 'German', deu = 'German', por = 'Portuguese', ita = 'Italian', rus = 'Russian', ara = 'Arabic', tam = 'Tamil', tel = 'Telugu' }
local CHANNELS = { [1] = 'Mono', [2] = 'Stereo', [6] = '5.1', [7] = '6.1', [8] = '7.1' }
local function channels(n) return n and (CHANNELS[n] or n .. ' ch') end
local CODEC = { HDMV_PGS_SUBTITLE = 'PGS', DVD_SUBTITLE = 'VobSub', SUBRIP = 'SRT', H264 = 'H.264', EAC3 = 'E-AC3', TRUEHD = 'TrueHD', OPUS = 'Opus', VORBIS = 'Vorbis' }
local function codec(t) local c = (t.codec or ''):upper(); return CODEC[c] or (c:find('^PCM') and 'PCM') or c end
local function language(t) return LANG[t.lang or ''] or t.lang or ('Track ' .. t.id) end
local SHAPES = { { 'As it was made', -1, 'no' }, { '16:9', 16 / 9, '16:9' }, { '4:3', 4 / 3, '4:3' }, { '1.85:1', 1.85, '1.85' }, { '2.35:1', 2.35, '2.35' }, { '2.39:1', 2.39, '2.39' } }
local function rows(kind)
  local r = {}
  if kind == 'audio' or kind == 'sub' then
    if kind == 'sub' then r[1] = { 'Off', '', not mp.get_property_number('sid'), function() mp.set_property('sid', 'no'); remember('sub', 'no') end, set = function() mp.set_property('sid', 'no') end, lang = 'no' } end
    for _, t in ipairs(p.tracks) do if t.type == kind then
      local d = {}
      if t.title and t.title ~= '' then d[#d + 1] = t.title end
      d[#d + 1] = channels(t['demux-channel-count'])
      if t.codec then d[#d + 1] = codec(t) end
      r[#r + 1] = { language(t), table.concat(d, ' · '), t.selected, function()
        mp.set_property(kind == 'audio' and 'aid' or 'sid', t.id)
        if t.lang then remember(kind, t.lang) end
      end, set = function() mp.set_property(kind == 'audio' and 'aid' or 'sid', t.id) end, lang = t.lang }
    end end
  elseif kind == 'speed' then
    for _, v in ipairs { .5, .75, 1, 1.25, 1.5, 1.75, 2, 2.5 } do r[#r + 1] = { v .. '×', v == 1 and 'Normal' or '', math.abs(p.speed - v) < .01, function() mp.set_property_number('speed', v) end } end
  elseif kind == 'second' then
    local now = mp.get_property_number('secondary-sid')
    r[1] = { 'Off', '', not now, function() mp.set_property('secondary-sid', 'no') end }
    for _, t in ipairs(p.tracks) do if t.type == 'sub' then r[#r + 1] = { language(t), t.title or codec(t), t.id == now, function() mp.set_property('secondary-sid', t.id) end } end end
  elseif kind == 'device' then
    local now = mp.get_property('audio-device')
    for _, d in ipairs(mp.get_property_native('audio-device-list') or {}) do if d.name == 'auto' or d.name:find('^wasapi/') then r[#r + 1] = { d.name == 'auto' and 'As set in Windows' or d.description or d.name, '', d.name == now, function() mp.set_property('audio-device', d.name) end } end end
  elseif kind == 'shape' then
    local now = mp.get_property_number('video-aspect-override', -1)
    for _, s in ipairs(SHAPES) do r[#r + 1] = { s[1], '', math.abs(s[2] - now) < .01 or (s[2] < 0 and now <= 0), function() mp.set_property('video-aspect-override', s[3]) end } end
  elseif kind == 'chapters' then
    local cur = current_chapter()
    for i, c in ipairs(p.chapters) do r[#r + 1] = { (c.title and c.title ~= '') and c.title or ('Chapter ' .. i), hms(c.time), c == cur, function() mp.commandv('seek', c.time, 'absolute+exact') end } end
  elseif kind == 'episodes' then
    local function name(q) return not data.shelf and q.title or q.season < 0 and q.show or q.show .. (q.title ~= '' and '  ·  ' .. q.title or '') end
    for i, q in ipairs(data.queue) do r[#r + 1] = { q.label, name(q), i - 1 == p.idx, function() mp.set_property_number('playlist-pos', i - 1) end, q.watched } end
  end
  return r
end
local TITLES = { audio = 'Audio', sub = 'Subtitles', speed = 'Speed', chapters = 'Chapters', episodes = 'Up next', second = 'Second subtitles', device = 'Sound output', shape = 'Aspect ratio', more = 'Options' }
-- The lists that the menu button's menu leads to.
local UNDER = { second = true, device = true, shape = true }
local function menu_page() return math.max(3, math.floor((H - 210) / 44)) end

-- putting the queue in another order ---------------------------------------
-- mpv's list and the one shown here change together. It lasts until the player closes.
local function requeue(from, to)
  if from == to or not data.queue[from] or not data.queue[to] then return end
  mp.commandv('playlist-move', from - 1, to > from and to or to - 1)
  local now = item(); local q = table.remove(data.queue, from); table.insert(data.queue, to, q)
  -- What is said to be missing before a video was about the one that used to come before it.
  for _, i in ipairs { from, from + 1, to, to + 1 } do if data.queue[i] then data.queue[i].gap = '' end end
  for i, e in ipairs(data.queue) do if e == now then p.idx = i - 1 end end
end
-- Where the list begins on screen, and how many rows it shows.
local function list_top() local n = math.min(menu_page(), #data.queue); return H - 124 - n * 44, n end
-- The place in the queue that the dragged row is over.
local function drop_at()
  local top, n = list_top(); local row = math.floor((my - held.off - top) / 44 + .5) + 1
  return math.max(1, math.min(#data.queue, scroll + math.max(1, math.min(n, row))))
end
-- A press that hardly moves is a click, and plays that video.
local function let_go()
  if held.moved then requeue(held.i, drop_at()) else mp.set_property_number('playlist-pos', held.i - 1); menu = nil end
  held = nil; dirty = true
end
-- At either end the list scrolls by itself.
local function mind_drag()
  if not held or not held.moved then return end
  local top, n = list_top(); local d = my < top + 14 and -1 or my > top + n * 44 - 14 and 1 or 0
  held.wait = d ~= 0 and held.wait + 1 or 0
  if held.wait >= 5 then held.wait = 0; scroll = math.max(0, math.min(scroll + d, #data.queue - n)) end
  dirty = true
end
-- The rows in the order they'd have if the dragged one were dropped now. They slide out of its way.
local function draw_queue(r, x1, x2, y1, n)
  local order = {}; for i = 1, #r do order[i] = i end
  if held and held.moved then table.remove(order, held.i); table.insert(order, drop_at(), held.i) end
  local function row(i, y, o)
    local e = r[i]
    if o then box(x1 + 8, y, x2 - 8, y + 42, o == 'held' and '2E3322' or INK, o == 'held' and 1 or .1, 8) end
    if e[3] then box(x1 + 8, y + 9, x1 + 11, y + 33, accent, 1, 1) end
    text(x1 + 22, y + 21, 4, 18, clip(e[1], 26), e[3] and accent or (e[5] and DIM or INK))
    text(x1 + 104, y + 21, 4, 17, clip(e[2], data.shelf and 48 or 29), e[5] and DIM or INK, .9)
    if o then for k = -1, 1 do box(x2 - 32, y + 20 + k * 5, x2 - 20, y + 21.5 + k * 5, o == 'held' and accent or DIM, 1) end end
  end
  for k = 1, n do
    local i = order[k + scroll]; local y = y1 + 46 + (k - 1) * 44
    if held and held.moved then
      local was = held.at[i]; if was and data.motion and math.abs(was - y) > .5 and math.abs(was - y) < 60 then y = was + (y - was) * .4 end; held.at[i] = y
      if i ~= held.i then row(i, y) end
    else row(i, y, add({ x1 + 8, y, x2 - 8, y + 42 }, 'row', { i = i, y = y })) end
  end
  if held and held.moved then row(held.i, math.max(y1 + 30, math.min(y1 + 60 + (n - 1) * 44, my - held.off)), 'held') end
end
local function open(m)
  if panel == 'keys' then panel = nil end
  if menu == m then menu = nil else
    menu = m; scroll = 0
    if UNDER[m] then p.tracks = mp.get_property_native('track-list') or p.tracks end
    for i, r in ipairs(rows(m)) do if r[3] then scroll = math.max(0, i - math.ceil(menu_page() / 2)) end end
  end
  last_move = mp.get_time(); dirty = true
end
-- The menu behind the menu button: what has no button of its own. Each entry has one of these: `on` (a switch), `step` (less and more), `to` (another list) or `go` (does it).
local show_panel
local function chosen(kind) for _, r in ipairs(rows(kind)) do if r[3] then return r[1] end end return '' end
local function delay(name) return { value = function() local v = mp.get_property_number(name, 0); return math.abs(v) < .005 and 'In time' or string.format('%.1f s %s', math.abs(v), v > 0 and 'later' or 'earlier') end,
  step = function(d) mp.set_property_number(name, math.floor((mp.get_property_number(name, 0) + d * .1) * 10 + .5) / 10) end, reset = function() mp.set_property_number(name, 0) end } end
local SUB_DELAY, SOUND_DELAY = delay('sub-delay'), delay('audio-delay')
local function options()
  local subs = 0; for _, t in ipairs(p.tracks) do if t.type == 'sub' then subs = subs + 1 end end
  local r = { { head = 'Picture' },
    { 'Fill the screen', on = mp.get_property_number('panscan', 0) > 0, go = function(on) mp.set_property_number('panscan', on and 0 or 1) end },
    { 'Aspect ratio', to = 'shape' },
    { 'Smooth out colour bands', on = mp.get_property_bool('deband'), go = function() mp.commandv('cycle', 'deband') end },
    { 'Take a picture', key = { 'screenshot', 'Ctrl+s' }, go = function() mp.commandv('screenshot') end, close = true },
    { head = 'Sound and subtitles' }, { 'Sound output', to = 'device' }, { 'Sound timing', step = SOUND_DELAY } }
  if subs > 0 then r[#r + 1] = { 'Subtitle timing', step = SUB_DELAY } end
  if subs > 1 then r[#r + 1] = { 'Second subtitles', to = 'second' } end
  r[#r + 1] = { head = 'More' }
  r[#r + 1] = { 'Repeat this video', on = mp.get_property('loop-file', 'no') ~= 'no', go = function(on) mp.set_property('loop-file', on and 'no' or 'inf') end }
  r[#r + 1] = { 'Media info', key = { 'script-binding vitrine/info', 'i' }, go = function() show_panel('info') end, close = true }
  r[#r + 1] = { 'Keys', key = { 'script-binding vitrine/keys', 'k' }, go = function() show_panel('keys') end, close = true }
  return r
end
local key_for
local function draw_options()
  local r, w, tall = options(), 372, 0
  local high = function(e) return e.head and 26 or 34 end
  for _, e in ipairs(r) do tall = tall + high(e) end
  local room = math.max(120, H - 118 - 76 - 62); local y2 = H - 118; local h = math.min(tall, room); local x2 = W - 28; local x1, y1 = x2 - w, y2 - h - 62
  -- In a small window it scrolls by entries, and stops when the last one is in view.
  local first, left = 1, tall; while left > room and first <= scroll do left = left - high(r[first]); first = first + 1 end; scroll = first - 1
  add({ x1, y1, x2, y2 }, function() end)
  box(x1, y1, x2, y2, WALL, .95, 16); text(x1 + 22, y1 + 28, 4, 24, TITLES.more, INK, 1, DISPLAY)
  local y = y1 + 52
  for i = first, #r do
    local e = r[i]; local t = high(e); if y + t > y2 - 8 then break end
    if e.head then text(x1 + 22, y + 15, 4, 14, e.head, accent)
    else
      local m, o = y + 17, false
      if not e.step then o = add({ x1 + 10, y, x2 - 10, y + 33 }, function() if e.to then open(e.to) else e.go(e.on); if e.close then menu = nil end end end) else o = add({ x1 + 10, y, x2 - 10, y + 33 }, function() end, { wheel = e.step.step, right = e.step.reset }) end
      if o then box(x1 + 10, y, x2 - 10, y + 33, INK, .1, 9) end
      text(x1 + 22, m, 4, 18, e[1], INK)
      if e.on ~= nil then
        box(x2 - 58, m - 10, x2 - 22, m + 10, e.on and accent or INK, e.on and 1 or .22, 10); local c = e.on and x2 - 32 or x2 - 48; box(c - 7, m - 7, c + 7, m + 7, e.on and WALL or INK, 1, 7)
      elseif e.step then
        for _, s in ipairs { { x2 - 172, '−', -1 }, { x2 - 38, '+', 1 } } do
          local so = add({ s[1] - 14, m - 13, s[1] + 14, m + 13 }, function() e.step.step(s[3]) end, { wheel = e.step.step, right = e.step.reset }); box(s[1] - 14, m - 13, s[1] + 14, m + 13, INK, so and .26 or .12, 13); text(s[1], m, 5, 20, s[2], so and accent or INK)
        end
        text(x2 - 105, m, 5, 15, e.step.value(), DIM)
      elseif e.to then text(x2 - 38, m, 6, 15, clip(chosen(e.to), 24), DIM); text(x2 - 22, m, 6, 20, '›', DIM)
      elseif e.key then
        local name = key_for(e.key[1], e.key[2]); if name then text(x2 - 22, m, 6, 15, name, DIM) end
      end
    end
    y = y + t
  end
  if tall > room then local b = h * h / tall; box(x2 - 5, y1 + 52 + (h - b) * math.min(1, (first - 1) / math.max(1, #r - 6)), x2 - 2, y1 + 52 + (h - b) * math.min(1, (first - 1) / math.max(1, #r - 6)) + b, DIM, .7, 1) end
end
local function draw_menu()
  if menu == 'more' then draw_options(); return end
  local r, page = rows(menu), menu_page()
  scroll = math.max(0, math.min(scroll, #r - page))
  local n = math.min(page, math.max(#r, 1))
  local w = menu == 'episodes' and (data.shelf and 560 or 400) or 320
  local x2, y2 = W - 28, H - 118
  local x1, y1 = x2 - w, y2 - n * 44 - 52
  add({ x1, y1, x2, y2 }, function() end)
  box(x1, y1, x2, y2, WALL, .93, 14)
  if UNDER[menu] then
    local o = add({ x1 + 8, y1 + 8, x2 - 8, y1 + 44 }, function() open('more') end); shape(x1 + 10, y1 + 16, I.left, o and accent or INK); text(x1 + 40, y1 + 28, 4, 24, TITLES[menu], o and accent or INK, 1, DISPLAY)
  else text(x1 + 20, y1 + 28, 4, 24, TITLES[menu], INK, 1, DISPLAY) end
  if #r == 0 then text(x1 + 20, y1 + 68, 4, 17, menu == 'sub' and 'No subtitles in this file' or 'Nothing here', DIM) end
  if menu == 'episodes' then draw_queue(r, x1, x2, y1, math.min(n, #r)) else for k = 1, math.min(n, #r) do
    local e = r[k + scroll]; local y = y1 + 46 + (k - 1) * 44
    local o = add({ x1 + 8, y, x2 - 8, y + 42 }, function() e[4](); menu = nil end)
    if o then box(x1 + 8, y, x2 - 8, y + 42, INK, .1, 8) end
    if e[3] then box(x1 + 8, y + 9, x1 + 11, y + 33, accent, 1, 1) end
    text(x1 + 22, y + 21, 4, 18, clip(e[1], 26), e[3] and accent or (e[5] and DIM or INK))
    text(x2 - 22, y + 21, 6, 15, clip(e[2], 24), DIM)
  end end
  if #r > page then
    local h = n * 44; local b = h * page / #r; local t = y1 + 46 + (h - b) * scroll / (#r - page)
    box(x2 - 5, t, x2 - 2, t + b, DIM, .7, 1)
  end
end

-- the wheel on the seek bar and the buttons --------------------------------
-- A language is only kept once the wheel has come to rest, so the ones it passes leave no trace.
local settle
local function forget_wheel() if settle then settle:kill(); settle = nil end end
-- One row up or down in the list that a button opens, without going round at the ends.
local function step(kind, d)
  if kind ~= 'chapters' then p.tracks = mp.get_property_native('track-list') or p.tracks end
  local r, at = rows(kind), nil
  for i, e in ipairs(r) do if e[3] then at = i end end
  local e = r[at and at - d or 1]
  if not e then return end
  if not e.set then e[4](); return end
  e.set(); forget_wheel()
  settle = mp.add_timeout(.6, function() settle = nil; if e.lang then remember(kind, e.lang) end end)
end
local function current(kind)
  for _, e in ipairs(rows(kind)) do if e[3] then return e[1] .. ((e[2] or '') ~= '' and '  ·  ' .. e[2] or '') end end
end
local WHEEL = {
  volume = { wheel = function(d) mp.commandv('add', 'volume', d * 5) end },
  speed = { wheel = function(d) mp.set_property_number('speed', math.max(.25, math.min(4, math.floor((p.speed + d * .1) * 100 + .5) / 100))) end, tip = function() return string.format('Speed %g×', p.speed) end, right = function() mp.set_property_number('speed', 1) end },
}
for _, kind in ipairs { 'audio', 'sub', 'chapters' } do WHEEL[kind] = { wheel = function(d) step(kind, d) end, tip = function() return current(kind) end } end
-- What a button is set to, just above it.
local function draw_tip()
  for i = 1, #hot do
    local b = hot[i]; local s = b.extra and b.extra.tip and over(b) and b.extra.tip()
    if s then
      s = clip(s, 48); local _, n = s:gsub('[^\128-\191]', ''); local w = n * 7.8 + 24; local cx = math.max(w / 2 + 28, math.min(W - w / 2 - 28, (b[1] + b[3]) / 2))
      box(cx - w / 2, b[2] - 36, cx + w / 2, b[2] - 6, WALL, .97, 8); text(cx, b[2] - 21, 5, 16, s, INK); return
    end
  end
end

-- keys ------------------------------------------------------------------
-- The list shows the keys that really do these things, so changes in input.conf show up too.
local KEY = { SPACE = 'Space', LEFT = '←', RIGHT = '→', UP = '↑', DOWN = '↓', PGUP = 'Page Up', PGDWN = 'Page Down', TAB = 'Tab', ESC = 'Esc', ENTER = 'Enter', BS = 'Backspace', DEL = 'Delete', INS = 'Insert', HOME = 'Home', END = 'End' }
local function key_name(k)
  local mods, last = k:match('^(.+%+)(.+)$'); if not last then mods, last = '', k end
  if last:match('^%u$') then mods = mods .. 'Shift+' end
  return (mods:gsub('%+', ' ')) .. (KEY[last] or (#last == 1 and last:upper()) or last)
end
local bound
local function read_keys()
  bound = {}
  for _, b in ipairs(mp.get_property_native('input-bindings') or {}) do
    local old = bound[b.key]
    if b.priority >= 0 and (not old or b.priority >= old.priority) then bound[b.key] = { priority = b.priority, cmd = b.cmd:gsub('%s+#.*$', ''):gsub('%s+', ' '):gsub('^ ', ''):gsub(' $', '') } end
  end
end
-- The key for a command: the usual one if it still does that, or another one that does.
function key_for(cmd, usual)
  if not bound then read_keys() end
  if bound[usual] and bound[usual].cmd == cmd then return key_name(usual) end
  local all = {}
  for k, b in pairs(bound) do if b.cmd == cmd then all[#all + 1] = k end end
  table.sort(all); return all[1] and key_name(all[1])
end
local KEYS = {
  { { 'Play', { 'Play or pause', { 'cycle pause', 'SPACE' } }, { 'Back or forward 5 seconds', { 'seek -5', 'LEFT' }, { 'seek 5', 'RIGHT' } }, { 'Back or forward 30 seconds', { 'seek -30', 'Shift+LEFT' }, { 'seek 30', 'Shift+RIGHT' } },
      { 'One frame back or forward', { 'frame-back-step', '<' }, { 'frame-step', '>' } }, { 'Slower or faster', { 'add speed -0.1', '-' }, { 'add speed 0.1', '+' } } },
    { 'Go to', { 'Previous or next video', { 'playlist-prev', ',' }, { 'playlist-next', '.' } }, { 'Previous or next chapter', { 'add chapter -1', 'PGUP' }, { 'add chapter 1', 'PGDWN' } }, { 'Skip the intro', { 'script-binding vitrine/skip', 'TAB' } }, { 'Episodes', { 'script-binding vitrine/episodes', 'e' } } } },
  { { 'Sound and picture', { 'Louder or quieter', { 'add volume 5', 'UP' }, { 'add volume -5', 'DOWN' } }, { 'Mute', { 'cycle mute', 'm' } }, { 'Audio or subtitles', { 'script-binding vitrine/audio', 'a' }, { 'script-binding vitrine/subs', 's' } }, { 'Smooth out colour bands', { 'cycle deband', 'b' } }, { 'Full screen', { 'cycle fullscreen', 'f' } } },
    { 'More', { 'Media info', { 'script-binding vitrine/info', 'i' } }, { 'Options', { 'script-binding vitrine/menu', 'o' } }, { 'This list', { 'script-binding vitrine/keys', 'k' } }, { 'Mark and save a scene', { 'script-binding vitrine/scene', 'c' } }, { 'Take a picture', { 'screenshot', 'Ctrl+s' } }, { 'Close the player', { 'script-message vitrine-close', 'q' } } } },
}
local function draw_keys()
  local w, h = math.min(940, W - 56), 506; local x1, y1 = (W - w) / 2, math.max(20, (H - h) / 2); local x2 = x1 + w
  box(-80, -80, W + 80, H + 80, '000000', .55)
  box(x1, y1, x2, y1 + h, WALL, .96, 14)
  text(x1 + 28, y1 + 36, 4, 27, 'Keys', INK, 1, DISPLAY)
  local half = (w - 56 - 40) / 2
  for col, groups in ipairs(KEYS) do
    local l = x1 + 28 + (col - 1) * (half + 40); local y = y1 + 76
    for _, g in ipairs(groups) do
      text(l, y, 4, 16, g[1], accent); y = y + 26
      for i = 2, #g do
        local x = l + half; local any
        for k = #g[i], 2, -1 do
          local name = key_for(g[i][k][1], g[i][k][2])
          if name then
            local _, n = name:gsub('[^\128-\191]', ''); local cw = math.max(28, n * 7.6 + 16); any = true
            box(x - cw, y - 11, x, y + 13, INK, .1, 6); box(x - cw, y - 12, x, y + 11, '2E3322', 1, 6); text(x - cw / 2, y, 5, 15, name, INK); x = x - cw - 6
          end
        end
        text(l, y, 4, 17, g[i][1], INK, any and 1 or .4); y = y + 30
      end
      y = y + 14
    end
  end
  text(x1 + 28, y1 + h - 26, 4, 15, 'Mouse wheel: back or forward 5 seconds, or whatever it is over: volume, speed, audio, subtitles, chapters', DIM)
  -- On top of everything, so any click closes it.
  add({ 0, 0, W, H }, function() panel = nil end)
  local o = over { x2 - 44, y1 + 18, x2 - 12, y1 + 50 }
  if o then box(x2 - 44, y1 + 18, x2 - 12, y1 + 50, INK, .14, 16) end
  text(x2 - 28, y1 + 33, 5, 24, '×', INK)
end

-- media info ------------------------------------------------------------
local facts = nil -- read once a second while the view is open
local rates = {} -- how much data the picture took, second by second
local RATES = 60
local function join(...)
  local out = {}
  for i = 1, select('#', ...) do local v = select(i, ...); if v and v ~= '' then out[#out + 1] = v end end
  return table.concat(out, '  ·  ')
end
local function mbps(v) if v and v > 0 then return v >= 1e6 and string.format('%.1f Mbps', v / 1e6) or string.format('%.0f kbps', v / 1e3) end end
local function size(v) if v and v > 0 then return v >= 2 ^ 30 and string.format('%.1f GB', v / 2 ^ 30) or string.format('%.0f MB', v / 2 ^ 20) end end
local function sharpness(w, h) return (w >= 3800 or h >= 2100) and '4K' or (w >= 2500 or h >= 1400) and '1440p' or (w >= 1900 or h >= 1060) and '1080p' or (w >= 1270 or h >= 700) and '720p' or h .. 'p' end
local function depth(v)
  local f = v['hw-pixelformat'] or v.pixelformat or ''
  return tonumber(f:match('^p0(1%d)') or f:match('p(1%d)[lb]?e?$')) or f ~= '' and 8 or nil
end
local function range(v, t)
  if t['dolby-vision-profile'] then return 'Dolby Vision' end
  return v.gamma == 'pq' and 'HDR10' or v.gamma == 'hlg' and 'HLG' or 'SDR'
end
local function picture_facts(f, t)
  local v = mp.get_property_native('video-params') or {}
  if not v.w then f.video = { 'No picture', '' }; return end
  local bits, light = depth(v), range(v, t)
  local shown = mp.get_property('video-target-params/gamma')
  local fps = mp.get_property_number('container-fps')
  f.badges = { sharpness(v.w, v.h), light, codec(t) .. (bits and bits > 8 and ' ' .. bits .. '-bit' or '') }
  f.video = { join(v.w .. ' × ' .. v.h, fps and string.format('%.4g fps', fps), bits and bits .. '-bit'), join(codec(t), light ~= 'SDR' and shown and shown ~= 'pq' and shown ~= 'hlg' and light .. ' shown in SDR' or light, mbps(mp.get_property_number('video-bitrate'))) }
end
local function sound_facts(f, t)
  local a, out = mp.get_property_native('audio-params') or {}, mp.get_property_native('audio-out-params') or {}
  local n = t['demux-channel-count'] or a['channel-count']
  f.audio = { join(language(t), channels(n), codec(t)), join(a.samplerate and string.format('%g kHz', a.samplerate / 1000), mbps(mp.get_property_number('audio-bitrate')), out['channel-count'] and out['channel-count'] ~= n and 'played as ' .. channels(out['channel-count']), t.title) }
  if f.badges then f.badges[#f.badges + 1] = join(channels(n)) end
end
local function read_facts()
  local f, by = { at = mp.get_time() }, {}
  for _, t in ipairs(mp.get_property_native('track-list') or {}) do if t.selected and not by[t.type] then by[t.type] = t end end
  if by.video then picture_facts(f, by.video) else f.video = { 'No picture', '' } end
  if by.audio then sound_facts(f, by.audio) else f.audio = { 'Off', '' } end
  local s = by.sub
  f.sub = s and { join(language(s), codec(s)), join(s.external and 'file beside the video' or 'in the video file', s.title) } or { 'Off', '' }
  local bytes = mp.get_property_number('file-size')
  f.file = { join(size(bytes), (mp.get_property('filename') or ''):upper():match('%.(%w+)$'), bytes and p.dur > 0 and mbps(bytes * 8 / p.dur) .. ' on average'), mp.get_property('filename') or '' }
  local hw = mp.get_property('hwdec-current'); local lost = mp.get_property_number('frame-drop-count', 0) + mp.get_property_number('decoder-frame-drop-count', 0); local hz = mp.get_property_number('display-fps')
  f.work = { hw and hw ~= '' and hw ~= 'no' and 'Decoded by the graphics card' or 'Decoded by the processor', join(hw ~= 'no' and hw, hz and hz > 0 and string.format('%.4g Hz screen', hz), lost == 0 and 'no frames dropped' or lost == 1 and '1 frame dropped' or string.format('%d frames dropped', lost)) }
  if not p.pause then
    rates[#rates + 1] = mp.get_property_number('video-bitrate', 0); if #rates > RATES then table.remove(rates, 1) end
  end
  facts = f; dirty = true
end
local function mind_info() if panel == 'info' and (not facts or mp.get_time() - facts.at >= 1) then read_facts() end end
local function draw_rates(x1, x2, y)
  local most = 1; for _, v in ipairs(rates) do most = math.max(most, v) end
  local w = (x2 - x1) / RATES
  for i = 1, RATES do
    local v = rates[i - (RATES - #rates)]
    box(x2 - (RATES - i + 1) * w, y - (v and math.max(2, 30 * v / most) or 2), x2 - (RATES - i) * w - 2, y, v and accent or INK, v and .35 + .65 * i / RATES or .12, 1)
  end
end
-- Stands at the upper left and stays while the film goes on.
local function draw_info(y1)
  if not facts then return end
  local x1, w = 28, 470; local x2, y2 = x1 + w, y1 + 424
  add({ x1, y1, x2, y2 }, function() end)
  box(x1, y1, x2, y2, WALL, .9, 14)
  text(x1 + 20, y1 + 30, 4, 24, 'Media info', INK, 1, DISPLAY)
  if add({ x2 - 44, y1 + 14, x2 - 12, y1 + 46 }, function() panel = nil end) then box(x2 - 44, y1 + 14, x2 - 12, y1 + 46, INK, .14, 16) end
  text(x2 - 28, y1 + 29, 5, 24, '×', INK)
  local x = x1 + 20
  for i, b in ipairs(facts.badges or {}) do if b ~= '' then
    local bw = #b * 8.4 + 20
    box(x, y1 + 54, x + bw, y1 + 80, i == 1 and accent or INK, i == 1 and 1 or .12, 7); text(x + bw / 2, y1 + 67, 5, 16, b, i == 1 and WALL or INK); x = x + bw + 6
  end end
  local y = y1 + 108
  for _, r in ipairs { { 'Picture', facts.video }, { 'Sound', facts.audio }, { 'Subtitles', facts.sub }, { 'File', facts.file }, { 'Playing', facts.work } } do
    text(x1 + 20, y, 4, 16, r[1], accent)
    text(x1 + 112, y, 4, 18, clip(r[2][1], 40), INK)
    if r[2][2] ~= '' then text(x1 + 112, y + 20, 4, 15, clip(r[2][2], 49), DIM) end
    y = y + 50
  end
  draw_rates(x1 + 20, x2 - 20, y2 - 20)
  text(x1 + 20, y2 - 62, 4, 14, 'Data for the picture, last minute', DIM)
end
function show_panel(name)
  panel = panel ~= name and name or nil; menu = nil; facts = nil; rates = {}
  if panel == 'keys' then read_keys() end
  mind_info(); dirty = true
end

-- main draw -------------------------------------------------------------
-- Kept apart from `thumb`: a late picture replaces that table while the old one is still on screen.
local thumb_on = false
local function hide_thumb() if thumb_on then mp.commandv('overlay-remove', 40); thumb_on = false end end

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
-- Two marks on the seek bar, with the scene lit up between them.
local function draw_marks(x1, x2, y)
  local at = function(t) return x1 + (x2 - x1) * math.max(0, math.min(1, t / p.dur)) end
  local a, b, k = at(scene.sa), at(scene.sb), ease(scene.k)
  box(math.min(a, b), y - 6, math.max(a, b), y + 6, accent, .5, 1, 6)
  box(math.min(a, b), y - 5, math.max(a, b), y + 5, accent, 1, 1)
  for i, x in ipairs { a, b } do
    if i == 1 or scene.b then
      local name = i == 1 and 'from' or 'to'
      local o = scene.b and add({ x - (i == 1 and 14 or 6), y - 18, x + (i == 1 and 6 or 14), y + 18 }, name) or dragging == name
      local l, h = x - (i == 1 and 4 or 0), (o and 17 or 14) * k
      box(l, y - h, l + 4, y + h, INK, 1, 2)
    end
  end
end
-- A strip at the upper left, clear of the subtitles. Its buttons are set from the right, and it returns where they begin.
local function strip(y2, w, buttons)
  local x1, y1 = 28, y2 - 48
  add({ x1, y1, x1 + w, y2 }, function() end); box(x1, y1, x1 + w, y2, WALL, .92, 14)
  local x = x1 + w - 8
  for i = #buttons, 1, -1 do local b = buttons[i]; if b then x = chip(x, y1 + 24, b[1], b[2], b[3]) end end
  return x1, y1 + 24
end
local function draw_scene(y2)
  local long = math.abs((scene.b or p.pos) - scene.a); long = scene.b and long < 10 and string.format('%.1f seconds', long) or hms(long)
  if scene.b then
    local x, y = strip(y2, 424, { { scene.playing and 'Stop' or 'Play it', scene.playing and function() scene.playing = nil; mp.set_property_bool('pause', true) end or scene_play }, { 'Save', scene_save, true }, { '×', scene_off } })
    text(x + 20, y - 9, 4, 18, 'Scene of ' .. long, INK); text(x + 20, y + 11, 4, 14, hms(scene.a) .. ' to ' .. hms(scene.b), DIM)
  else
    local x, y = strip(y2, 300, { { 'End here', scene_end, true }, { '×', scene_off } })
    box(x + 13, y - 9, x + 31, y + 9, accent, .5, 9, 7); box(x + 18, y - 4, x + 26, y + 4, accent, 1, 4)
    text(x + 42, y, 4, 18, 'Scene  ' .. long, INK)
  end
end
-- The scenes of this evening stand on a little shelf. A new one comes down onto it when it's saved.
local function draw_saving(y2)
  local s = saving; local x, y, left
  if s.state == 'saving' then
    x, y = strip(y2, 424, { { 'Stop', function() mp.commandv('script-message', 'vitrine-scene-stop') end } }); left = 'Saving the scene' .. (s.more > 0 and ', ' .. s.more .. ' more' or '')
  elseif s.state == 'saved' then
    x, y = strip(y2, (s.extra or '') ~= '' and 560 or 480, { { 'Show it', function() mp.set_property_bool('pause', true); mp.commandv('script-message', 'vitrine-scene-show') end } }); left = 'Saved' .. ((s.extra or '') ~= '' and ', ' .. s.extra or '')
  elseif s.state == 'failed' then
    x, y = strip(y2, math.max(560, math.min(760, 40 + 7 * #(s.text or ''))), {}); text(x + 20, y - 9, 4, 18, "The scene wasn't saved", INK); text(x + 20, y + 11, 4, 14, clip(s.text, 104), DIM); return
  else x, y = strip(y2, 424, {}); left = 'Stopped. Nothing was saved.' end
  local sx, sy, sw = x + 18, y + 13, 68
  box(sx, sy, sx + sw, sy + 2, INK, .3, 1)
  if s.state == 'saving' then box(sx, sy, sx + sw * s.part, sy + 2, accent, 1, 1) end
  for i, k in ipairs(shelf) do
    -- down, and up again a little
    local up = k < .7 and 34 * (1 - (k / .7) ^ 2) or 5 * math.sin((k - .7) / .3 * math.pi)
    local h = 20 + (i * 7) % 5; local bx = sx + 3 + (i - 1) * 7
    box(bx, sy - h - up, bx + 5, sy - up, accent, math.min(1, k * 4) * (i == #shelf and 1 or .55), 1)
  end
  if s.state == 'saved' then text(sx + sw + 16, y - 9, 4, 18, left, INK); text(sx + sw + 16, y + 11, 4, 14, clip(s.text, 38), DIM) else text(sx + sw + 16, y, 4, 18, left, INK) end
end
local function draw_fly(y2)
  local k = ease(fly.k); local x1, x2, y = 28, W - 28, H - 92
  local a, b = x1 + (x2 - x1) * fly.a, x1 + (x2 - x1) * fly.b
  local tx, ty, up = 49 + #shelf * 7, y2 - 40, math.sin(fly.k * math.pi) * 60
  local l, r = a + (tx - a) * k, b + (tx + 5 - b) * k; local top = y - 5 + (ty - y + 5) * k - up; local tall = 10 + 12 * k
  box(l, top, r, top + tall, accent, .35, 2, 8); box(l, top, r, top + tall, accent, 1, 1)
end
local function draw_controls(q, left)
  box(-80, H - 120, W + 80, H + 80, '000000', .78, 0, 40)
  box(-80, -80, W + 80, 60, '000000', .6, 0, 40)
  -- top: back to the shelf with the video small below it, title
  icon('back', 44, 44, function() mp.commandv('script-message', 'vitrine-mini') end)
  if q then
    text(76, q.title ~= '' and 34 or 44, 4, 27, clip(q.show or q.label, 60), INK, 1, DISPLAY)
    if q.title ~= '' then text(77, 60, 4, 16, q.label .. '  ' .. clip(q.title, 70), DIM) end
  end
  local clock = 'Ends at ' .. os.date('%H:%M', os.time() + math.floor(math.max(0, left) / math.max(p.speed, .1)))
  icon('min', W - 88, 44, function() mp.commandv('script-message', 'vitrine-window', 'min') end, .7)
  icon('close', W - 44, 44, function() mp.commandv('script-message', 'vitrine-close') end, .7)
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
    box(a, y - h, math.min(b, x1 + (x2 - x1) * frac), y + h, accent, scene and .4 or 1, 1)
  end
  box(x1 + (x2 - x1) * frac - 7, y - 7, x1 + (x2 - x1) * frac + 7, y + 7, INK, on and 1 or 0, 7)
  if scene and p.dur > 0 then draw_marks(x1, x2, y) end
  if on and p.dur > 0 and inside and not menu and dragging ~= 'from' and dragging ~= 'to' then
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
  local from, to = p.idx, p.idx
  local function near(e) return e and q and e.season == q.season and e.entry == q.entry end
  while near(data.queue[from]) do from = from - 1 end
  while near(data.queue[to + 2]) do to = to + 1 end
  if q and #data.queue > 1 and (to > from or not data.shelf) then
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
  icon((p.mute or p.vol == 0) and 'mute' or 'vol', 186, cy, function() mp.commandv('cycle', 'mute') end, .85, WHEEL.volume)
  local vx1, vx2 = 210, 300
  add({ vx1 - 6, cy - 12, vx2 + 6, cy + 12 }, 'volume', WHEEL.volume); bar.v1, bar.v2 = vx1, vx2
  -- The bar reaches up to the loudest volume allowed. What is above 100% has the accent colour, and a notch shows where that begins.
  local top = math.max(100, p.vol_max); local at = function(v) return vx1 + (vx2 - vx1) * math.min(1, v / top) end
  box(vx1, cy - 1.5, vx2, cy + 1.5, INK, .25, 1); box(vx1, cy - 1.5, at(math.min(100, p.vol)), cy + 1.5, INK, p.mute and .3 or 1, 1)
  if p.vol > 100 then box(at(100), cy - 1.5, at(p.vol), cy + 1.5, accent, p.mute and .3 or 1, 1) end
  if top > 100 then box(at(100) - .75, cy - 5, at(100) + .75, cy + 5, INK, .6) end
  text(318, cy, 4, 18, hms(p.pos) .. '  /  ' .. hms(p.dur), INK)
  icon('full', W - 48, cy, function() mp.commandv('cycle', 'fullscreen') end, .85)
  icon('more', W - 92, cy, function() open('more') end, .85); if menu == 'more' or UNDER[menu] then box(W - 98, cy + 17, W - 86, cy + 19, accent, 1, 1) end
  local x = W - 120
  if #data.queue > 1 then x = chip(x, cy, data.shelf and 'Queue' or 'Episodes', function() open('episodes') end, menu == 'episodes') end
  if #p.chapters > 1 then x = chip(x, cy, 'Chapters', function() open('chapters') end, menu == 'chapters', WHEEL.chapters) end
  x = chip(x, cy, 'Subtitles', function() open('sub') end, menu == 'sub', WHEEL.sub)
  x = chip(x, cy, 'Audio', function() open('audio') end, menu == 'audio', WHEEL.audio)
  x = chip(x, cy, (p.speed == 1 and '1' or string.format('%g', p.speed)) .. 'x', function() open('speed') end, menu == 'speed', WHEEL.speed)
  if p.dur > 0 then chip(x, cy, 'Scene', scene_key, scene ~= nil) end
  if menu then draw_menu() else draw_tip() end
end
local function draw()
  dirty = false
  hot = {}
  if mini then hide_thumb(); ov:remove(); return end
  ass = assdraw.ass_new()
  local real = visible
  local q, nxt = item(), item(p.idx + 1)

  -- prompts are visible even when the controls are hidden
  visible = 1
  local ch, ch_end = current_chapter(); local kind = chapter_kind(ch, ch_end)
  local lift = real > 0 and 128 or 40
  local left = p.dur - p.pos
  local carded = false
  if kind == 'intro' and p.dur > 0 and not menu then
    local key = key_for('script-binding vitrine/skip', 'TAB')
    local say = (key and 'Press ' .. key .. ' to skip ' or 'Skip ') .. ((ch.title or ''):lower():find('recap') and 'recap' or 'intro')
    local b = { W - 28 - 34 - #say * 8.4, H - lift - 44, W - 28, H - lift }
    local o = add(b, do_skip); box(b[1], b[2], b[3], b[4], o and accent or WALL, o and 1 or .85, 22)
    text((b[1] + b[3]) / 2, (b[2] + b[4]) / 2, 5, 19, say, o and WALL or INK)
  elseif nxt and data.autoplay and not menu and p.dur > 60 and (left <= data.upnext or kind == 'credits') and left > 0 and skipped_card ~= p.idx then
    carded = true
    local b = { W - 388, H - lift - 84, W - 28, H - lift }
    local o = add(b, function() mp.commandv('playlist-next') end)
    box(b[1], b[2], b[3], b[4], WALL, .92, 14)
    box(b[1], b[4] - 3, b[1] + (b[3] - b[1]) * math.max(0, 1 - left / math.max(data.upnext, 1)), b[4], accent, 1)
    text(b[1] + 20, b[2] + 24, 4, 15, 'Next: ' .. nxt.label .. ((nxt.gap or '') ~= '' and '  ·  ' .. nxt.gap or ''), DIM)
    local name = nxt.title ~= '' and nxt.title or nxt.label
    if q and nxt.entry ~= q.entry then name = nxt.show end
    text(b[1] + 20, b[2] + 52, 4, 21, clip(name, 30), o and accent or INK, 1, DISPLAY)
    if add({ b[3] - 34, b[2] + 4, b[3] - 6, b[2] + 32 }, function() skipped_card = p.idx end) then box(b[3] - 34, b[2] + 4, b[3] - 6, b[2] + 32, INK, .14, 14) end
    text(b[3] - 20, b[2] + 17, 5, 20, '×', INK)
  end
  local low = 138
  if scene then draw_scene(low); low = low + 56 end
  if saving then draw_saving(low) end
  if fly then draw_fly(low) end
  if note and not menu then draw_note(lift + (carded and 96 or 0)) end
  if panel == 'info' then draw_info(low - 48) end
  visible = real
  if visible > 0 then draw_controls(q, left) else hide_thumb() end
  if panel == 'keys' then hide_thumb(); visible = 1; draw_keys(); visible = real end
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
  if mini then want = 0 end
  if want ~= visible then
    visible = want == 1 and math.min(1, visible + .25) or math.max(0, visible - .12); dirty = true
    -- lift plain subtitles above the controls while they are showing
    if visible > 0 and not sub_base then
      sub_base = mp.get_property_number('sub-pos', 100); mp.set_property_number('sub-pos', math.min(sub_base, 82))
    elseif visible == 0 and sub_base then mp.set_property_number('sub-pos', sub_base); sub_base = nil end
  end
  mind_note(); mind_scene(); mind_info(); mind_drag()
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
  if (dragging == 'from' or dragging == 'to') and scene and scene.b then scene_drag(false) end
  if held and not held.moved and math.abs(y - held.y) > 6 then held.moved = true end
  if dragging == 'volume' then mp.set_property_number('volume', bar_volume(mx)) end
end)
local function obs(name, kind, f) mp.observe_property(name, kind, function(_, v) f(v); if visible > 0 or panel then dirty = true end end) end
local last_draw = 0
mp.observe_property('time-pos', 'number', function(_, v)
  p.pos = v or 0
  if mp.get_time() - last_draw > .2 then last_draw = mp.get_time(); dirty = true end
end)
obs('duration', 'number', function(v) p.dur = v or 0 end)
obs('pause', 'bool', function(v) p.pause = v; last_move = mp.get_time() end)
obs('volume-max', 'number', function(v) p.vol_max = v or 100 end)
obs('volume', 'number', function(v) p.vol = v or 0; last_move = mp.get_time() end)
obs('mute', 'bool', function(v) p.mute = v end)
obs('speed', 'number', function(v) p.speed = v or 1 end)
obs('playlist-pos', 'number', function(v)
  if v == p.idx then return end -- the queue was only put in another order
  held = nil; p.idx = v or 0; accent = (item() or {}).accent or GLASS; menu = nil; forget_wheel(); facts = nil; rates = {}; last_ask = -1; hide_thumb(); thumb = nil; last_move = mp.get_time()
end)
obs('chapter-list', 'native', function(v) p.chapters = v or {} end)
obs('track-list', 'native', function(v) p.tracks = v or {} end)
obs('demuxer-cache-time', 'number', function(v) p.cache = v or 0 end)
mp.observe_property('user-data/vitrine', 'native', function(_, v) take(v); accent = (item() or {}).accent or GLASS end)
mp.register_script_message('vitrine-thumb-ready', function(w, h, file) thumb = { w = tonumber(w), h = tonumber(h), file = file }; dirty = true end)

-- Small below the shelf, the video waits without controls, and nothing stays open. It goes on once it's large again.
mp.register_script_message('vitrine-mini', function(on, full)
  mini = on == 'yes'; mp.set_property_bool('pause', mini); menu = nil; panel = nil; held = nil; dragging = nil; if scene then scene_off() end
  if full then data.full = full == 'yes' end
  last_move = mp.get_time(); dirty = true
end)

local click
function click(e)
  if e.event == 'press' then click({ event = 'down' }); click({ event = 'up' }); return end
  if e.event == 'down' then
    last_move = mp.get_time()
    for i = #hot, 1, -1 do
      if over(hot[i]) then
        local a = hot[i].act
        if a == 'seek' then dragging = 'seek'; mp.commandv('seek', bar_time(mx), 'absolute+exact')
        elseif a == 'volume' then dragging = 'volume'; mp.set_property_number('volume', bar_volume(mx))
        elseif a == 'from' or a == 'to' then dragging = a
        elseif a == 'row' then dragging = 'row'; local r = hot[i].extra; held = { i = r.i, y = my, off = my - r.y, at = {}, wait = 0 }
        else dragging = 'ui'; a() end
        dirty = true; return
      end
    end
    if menu then menu = nil; dragging = 'ui'; dirty = true; return end
    if my < 60 and not mp.get_property_bool('fullscreen') then dragging = 'ui'; mpv_lets_go(true); mp.commandv('script-message', 'vitrine-window', 'drag'); return end
    dragging = nil; mp.commandv('cycle', 'pause')
  elseif e.event == 'up' then
    if dragging == 'seek' and p.dur > 0 then mp.commandv('seek', bar_time(mx), 'absolute+exact') end
    if (dragging == 'from' or dragging == 'to') and scene and scene.b then scene_drag(true) end
    if held and e.canceled then held = nil; put_back = mp.get_time() elseif held then let_go() end
    mpv_lets_go(false); dragging = nil; dirty = true
  end
end
mp.add_forced_key_binding('MBTN_LEFT', 'click', click, { complex = true })
mp.add_forced_key_binding('MBTN_LEFT_DBL', 'dbl', function()
  for i = 1, #hot do if over(hot[i]) then return end end
  mp.commandv('cycle', 'fullscreen')
end)
-- A right click plays or pauses wherever the mouse is, apart from the speed, which it sets back to normal.
mp.add_forced_key_binding('MBTN_RIGHT', 'right', function()
  if panel == 'keys' then return end
  for i = #hot, 1, -1 do if hot[i].extra and hot[i].extra.right and over(hot[i]) then hot[i].extra.right(); dirty = true; return end end
  mp.commandv('cycle', 'pause')
end)
local function wheel(d, name)
  mp.add_forced_key_binding(name, name, function()
    if panel == 'keys' then return end
    for i = #hot, 1, -1 do if hot[i].extra and hot[i].extra.wheel and over(hot[i]) then hot[i].extra.wheel(d); last_move = mp.get_time(); dirty = true; return end end
    if menu then scroll = scroll - d; dirty = true else mp.commandv('seek', d * 5); last_move = mp.get_time() end
  end)
end
wheel(1, 'WHEEL_UP'); wheel(-1, 'WHEEL_DOWN')
mp.add_forced_key_binding('ESC', 'escape', function()
  if held or mp.get_time() - put_back < .2 then held = nil; put_back = -1; dirty = true elseif panel then panel = nil; dirty = true elseif menu then menu = nil; dirty = true elseif scene then scene_off() elseif mp.get_property_bool('fullscreen') and not data.full then mp.set_property_bool('fullscreen', false) else mp.commandv('script-message', 'vitrine-close') end
end)
mp.add_key_binding(nil, 'audio', function() open('audio') end)
mp.add_key_binding(nil, 'subs', function() open('sub') end)
mp.add_key_binding(nil, 'episodes', function() open('episodes') end)
mp.add_key_binding('TAB', 'skip', do_skip)
mp.add_key_binding('i', 'info', function() show_panel('info') end)
mp.add_key_binding('o', 'menu', function() open('more') end); mp.add_key_binding('MENU', 'menu-key', function() open('more') end)
mp.add_key_binding('k', 'keys', function() show_panel('keys') end)
mp.add_key_binding('c', 'scene', scene_key)
-- What was set for one title means nothing to the next. Repeating ends with the video.
local usual, set_for
local function fresh_title()
  local names = { 'sub-delay', 'audio-delay', 'video-aspect-override' }; local e = (item() or {}).entry
  if not usual then usual = {}; for _, n in ipairs(names) do usual[n] = mp.get_property(n) end; usual.loop = mp.get_property('loop-file') elseif e ~= set_for then for _, n in ipairs(names) do if usual[n] then mp.set_property(n, usual[n]) end end end
  if usual.loop then mp.set_property('loop-file', usual.loop) end; set_for = e
end
mp.register_event('file-loaded', function() fresh_title(); skipped_card = nil; note = nil; fly = nil; if scene then scene_off() end; last_move = mp.get_time(); dirty = true end)
