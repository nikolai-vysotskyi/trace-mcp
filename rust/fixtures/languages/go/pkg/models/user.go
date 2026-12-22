package models

import (
	"fmt"

	mylog "github.com/sirupsen/logrus"
)

type User struct {
	ID   int    `json:"id"`
	Name string `json:"name"`
	*Base
}

type Repository interface {
	FindByID(id int) (*User, error)
	Save(user *User) error
}

type Alias = string

const MaxRetries = 3

var DefaultUser User

func NewUser(name string) *User {
	fmt.Println(mylog.Level, name)
	return &User{Name: name}
}

func (u *User) FullName() string {
	return u.Name
}

func (u User) String() string {
	return u.Name
}
