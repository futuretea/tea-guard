package svc

import (
	"fmt"
	"example.com/demo/internal/db"
	. "example.com/demo/internal/db"
	"github.com/foo/bar"
)

func Run(flag bool) string {
	if flag {
		return fmt.Sprintf("%s-%v", db.Query(), bar.Version)
	}
	return Query()
}
