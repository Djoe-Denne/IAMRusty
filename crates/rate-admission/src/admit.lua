-- One fixed-window decision for 1-3 keys, in one Redis hash slot.
-- ARGV[1] = window in milliseconds; the remaining entries are per-key limits.
-- No writes until every counter, expiry and limit has passed validation.
if #KEYS < 1 or #KEYS > 3 or #ARGV ~= #KEYS + 1 then
    return -1
end
local window = tonumber(ARGV[1])
if not window or window < 1000 or window > 3600000 then
    return -1
end

local counts = {}
local retry = 0
for i, key in ipairs(KEYS) do
    local limit = tonumber(ARGV[i + 1])
    if not limit or limit < 1 or limit > 4294967295 then
        return -1
    end
    local value = redis.call('GET', key)
    if value then
        local ttl = redis.call('PTTL', key)
        if ttl < 0 or ttl > window or #value > 10 or not string.match(value, '^[1-9]%d*$') then
            return -1
        end
        local count = tonumber(value)
        if count > 4294967295 then
            return -1
        end
        counts[i] = count
        if count >= limit then
            retry = math.max(retry, ttl, 1)
        end
    end
end
if retry > 0 then
    return retry
end

for i, key in ipairs(KEYS) do
    if counts[i] then
        redis.call('SET', key, counts[i] + 1, 'KEEPTTL')
    else
        redis.call('SET', key, 1, 'PX', window)
    end
end
return 0
