package main

import "github.com/labstack/echo/v4"

func main() {
	e := echo.New()
	e.GET("/ping", ping)
	e.CONNECT("/tunnel", tunnel)
	e.Static("/assets", "./public")
	v1 := e.Group("/v1")
	e.Use(Logger())
	e.Pre(RemoveTrailingSlash())
	v1.POST("/items", createItem)
}
