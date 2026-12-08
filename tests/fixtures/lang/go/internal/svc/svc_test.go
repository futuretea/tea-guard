package svc_test

import "example.com/demo/internal/svc"

func Helper() string {
	return svc.Run(true)
}
