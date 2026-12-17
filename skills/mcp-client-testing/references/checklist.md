# Capability checklist

| Capability | How to exercise it |
|------------|--------------------|
| Tools | `tools/list`, then call `add` with `{"a": 1, "b": 2}` |
| Structured output | Call `structured_weather`, `structured_list` and `structured_scalar` |
| Multi round-trip requests | Call `elicit_form` and answer the returned input request |
| Tasks | Declare the tasks extension and call `task_slow_compute` |
| Subscriptions | `subscriptions/listen` for `test://dynamic/timestamp` |
| Skills | `skills/list`, `skills/get`, then `resources/directory/read` |
| Cache hints | Inspect `ttlMs` and `cacheScope` on list and read results |
| Standard headers | Call `region_echo` and send the `Mcp-Param-Region` header |
