/* Fails the build when quickjs.h selects another JSValue than build.rs found for src/lib.rs. */
#include "quickjs.h"

#if defined(JS_NAN_BOXING) != defined(SERVO_QUICKJS_NAN_BOXING)
#error "build.rs did not find the JSValue representation that quickjs.h selects"
#endif
#ifdef JS_NAN_BOXING
_Static_assert(sizeof(JSValue) == 8, "src/lib.rs has the NaN-boxed JSValue as one 64-bit word");
#else
_Static_assert(sizeof(JSValue) == 16, "src/lib.rs has the JSValue struct as 16 bytes");
#endif
