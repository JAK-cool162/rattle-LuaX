// Tiny Lua 5.4 host: runs one script with the system liblua5.4 (no headers
// needed). Exit status is 0 only if the script finishes without error.
#include <stdio.h>
#include <stddef.h>
#include <stdint.h>
typedef struct lua_State lua_State;
lua_State *luaL_newstate(void);
void luaL_openlibs(lua_State *);
int luaL_loadfilex(lua_State *, const char *, const char *);
int lua_pcallk(lua_State *, int, int, int, intptr_t, void *);
const char *lua_tolstring(lua_State *, int, size_t *);
int main(int argc, char **argv) {
  if (argc < 2) { fprintf(stderr, "usage: host script.lua\n"); return 2; }
  lua_State *L = luaL_newstate();
  luaL_openlibs(L);
  if (luaL_loadfilex(L, argv[1], NULL) || lua_pcallk(L, 0, 0, 0, 0, NULL)) {
    fprintf(stderr, "FAILED: %s\n", lua_tolstring(L, -1, NULL));
    return 1;
  }
  return 0;
}
