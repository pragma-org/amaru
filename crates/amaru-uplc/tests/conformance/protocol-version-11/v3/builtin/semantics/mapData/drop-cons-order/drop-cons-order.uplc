(program 1.1.0
  [ (builtin mapData)
    [ [ (force (builtin mkCons))
        [ [ (builtin mkPairData) (con data (I 9)) ] (con data (I 90)) ] ]
      [ [ (force (builtin dropList)) (con integer 2) ]
        [ (builtin unMapData) (con data (Map [(I 0, I 0), (I 1, I 10), (I 2, I 20), (I 3, I 30)])) ] ] ] ]
)
