package models

// Label is declared before its receiver type.
func (u *User) Label() string {
	return u.Name
}

type User struct {
	Name string
}
