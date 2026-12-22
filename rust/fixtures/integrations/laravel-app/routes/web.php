<?php

use App\Http\Controllers\UserController;
use App\Http\Controllers\PostController;
use App\Support\helpers;

Route::get('/', function () { return view('home'); })->name('home');
Route::get('/users', [UserController::class, 'index'])->name('users.index');
Route::post('/users', [UserController::class, 'store'])->middleware(['auth']);
Route::resource('posts', PostController::class);
Route::prefix('api')->middleware('auth:api')->group(function () {
    Route::get('/health', [UserController::class, 'health']);
});
