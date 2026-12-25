-- Applies a batch of chain messages (see redis.rs for keys and arguments). Same rule as
-- hm_stream::link: a block must name a block we hold, a rollback removes everything after its target.
-- Block numbers stay strings, so that Lua never formats them as floats.
local prefix, chain = KEYS[1], ARGV[1]
local max_blocks, max_events = tonumber(ARGV[4]), tonumber(ARGV[5])
local function key(name) return prefix .. ':' .. name .. ':' .. chain end
local state, blocks, hashes = key('chain'), key('blocks'), key('hash')
local events, refs, written = key('events'), key('refs'), key('written')

if (redis.call('HGET', state, 'next') or '0') ~= ARGV[2] then return 'moved' end

local gap = redis.call('HGET', state, 'gap') or ''
local whole = redis.call('HGET', state, 'whole') == '1'
local total = tonumber(redis.call('HGET', state, 'events') or '0')
local clock = redis.call('TIME')
local now = clock[1] .. string.format('%03d', math.floor(tonumber(clock[2]) / 1000))

local function remove(number)
  -- refs: the number of events, then intent:index of each event that belongs to an intent.
  local ref = redis.call('HGET', refs, number)
  total = total - tonumber(string.match(ref, '^%d+'))
  for id, index in string.gmatch(ref, '(%x+):(%d+)') do
    redis.call('HDEL', prefix .. ':intent:' .. id, chain .. ':' .. number .. ':' .. index)
  end
  for _, name in ipairs({ hashes, events, refs, written }) do redis.call('HDEL', name, number) end
  redis.call('ZREM', blocks, number)
end

local function remove_after(number)
  for _, n in ipairs(redis.call('ZRANGEBYSCORE', blocks, '(' .. number, '+inf')) do remove(n) end
end

local function insert(number, hash, time, count, body, ref)
  redis.call('ZADD', blocks, number, number)
  redis.call('HSET', hashes, number, hash)
  redis.call('HSET', refs, number, count .. ref)
  redis.call('HSET', written, number, now)
  if count ~= '0' then redis.call('HSET', events, number, body) end
  redis.call('HSET', state, 'tip_time', time)
  total = total + tonumber(count)
end

local function holds(number, hash) return redis.call('HGET', hashes, number) == hash end
local function empty() return redis.call('ZCARD', blocks) == 0 end

local function trim()
  while true do
    local count = redis.call('ZCARD', blocks)
    if count <= 1 or (count <= max_blocks and total <= max_events) then return end
    remove(redis.call('ZRANGE', blocks, 0, 0)[1])
    whole = false
  end
end

local i = 6
while i <= #ARGV do
  local offset, op, number, hash = ARGV[i], ARGV[i + 1], ARGV[i + 2], ARGV[i + 3]
  local connects = true
  if op == 'B' then
    local prev, prev_hash, time = ARGV[i + 4], ARGV[i + 5], ARGV[i + 6]
    local count, body, intents = ARGV[i + 7], ARGV[i + 8], tonumber(ARGV[i + 9])
    local first = i + 10
    i = first + 3 * intents
    if not holds(number, hash) then
      if prev == '' then
        remove_after('-1')
        whole = true
      elseif holds(prev, prev_hash) then
        remove_after(prev)
      elseif whole or not empty() then
        connects = false
      end
      if connects then
        local ref = ''
        for at = first, i - 1, 3 do
          local id, index = ARGV[at], ARGV[at + 1]
          redis.call('HSET', prefix .. ':intent:' .. id, chain .. ':' .. number .. ':' .. index, ARGV[at + 2])
          ref = ref .. ' ' .. id .. ':' .. index
        end
        insert(number, hash, time, count, body, ref)
        trim()
        gap = ''
      end
    end
  else
    i = i + 4
    local oldest = redis.call('ZRANGE', blocks, 0, 0)[1]
    if number == '' then
      remove_after('-1')
      whole = true
    elseif holds(number, hash) then
      remove_after(number)
    elseif not whole and (not oldest or tonumber(number) < tonumber(oldest)) then
      -- Older than what is kept. The rollback itself says that its target is on the chain.
      remove_after('-1')
      insert(number, hash, '0', '0', '', '')
    else
      connects = false
    end
    if connects then gap = '' end
  end
  if not connects and gap == '' then gap = offset end
end

local tip = redis.call('ZRANGE', blocks, -1, -1)[1] or ''
redis.call('HSET', state, 'next', ARGV[3], 'gap', gap, 'whole', whole and '1' or '0', 'events', total,
  'tip', tip, 'tip_hash', tip ~= '' and redis.call('HGET', hashes, tip) or '')
return gap == '' and 'ok' or 'gap'
