package main

import "github.com/gin-gonic/gin"

func main() {
	r := gin.Default()
	r.GET("/ping", Ping)
	r.POST("/users", CreateUser)
	r.Static("/assets", "./public")
	api := r.Group("/api")
	api.Use(AuthMiddleware())
	api.GET("/items", ListItems)
}
