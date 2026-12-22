package com.example;

import java.util.List;
import java.util.*;
import static java.lang.Math.PI;

@RestController
@RequestMapping("/api")
public class ApiController extends BaseService implements UserService, Serializable {
    private final String name;
    public static final int MAX = 100;
    private int count;

    public ApiController(String name) {
        this.name = name;
    }

    @GetMapping("/users")
    public List<User> getUsers() {
        return null;
    }

    public void helper() {}

    public enum Color {
        RED,
        GREEN,
        BLUE;
    }

    public interface Repository extends CrudRepository {
        User findById(long id);
    }

    public static class Inner {
        void go() {}
    }
}

enum Status {
    ACTIVE,
    INACTIVE
}

@interface MyAnno {
    String value();
}
