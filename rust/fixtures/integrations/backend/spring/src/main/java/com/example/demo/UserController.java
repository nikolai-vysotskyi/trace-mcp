package com.example.demo;

@RestController
@RequestMapping("/api/users")
public class UserController {
  @GetMapping("/{id}")
  public User getById(@PathVariable long id) { return null; }

  @PostMapping
  public User create(@RequestBody User user) { return null; }

  @RequestMapping(value = "/search", method = RequestMethod.GET)
  public java.util.List<User> search() { return null; }
}
