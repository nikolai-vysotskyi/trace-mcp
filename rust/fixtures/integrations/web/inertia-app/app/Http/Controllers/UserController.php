<?php

namespace App\Http\Controllers;

class UserController extends Controller
{
    public function index()
    {
        return \Inertia\Inertia::render('Users/Index', [
            'users' => $users,
            'count' => 0,
        ]);
    }
}
