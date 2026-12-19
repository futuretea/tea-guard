package sample

func TestValue(t *testing.T) {
    assert.Equal(t, want, got)
    require.Equal(t, read(), read())
    // require.Equal(t, got, got)
    t.Log("assert.Equal(t, got, got)")
}
