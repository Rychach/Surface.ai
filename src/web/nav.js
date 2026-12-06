// Turn-by-turn navigation for the Ride page: pure logic, no page or map
// access, so it can be tested on its own. The Ride page feeds it location
// fixes and shows what it returns.
//
// A route is what POST /api/nav/route returns in `routes[n]`.
export function createNavigator(route, options = {}) {
  void route; void options;
  throw new Error("Navigation isn't built yet.");
}
